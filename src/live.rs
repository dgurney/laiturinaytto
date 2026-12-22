//! Station-side modem sender for bilingual and two-departure layouts.
use crate::{
    hsl::{Feed, Platform, Train},
    machine::{Display, MINUTE_SECONDS, Machine, Packet},
};
use chrono::Utc;

impl Train {
    fn minutes(&self, now: i64) -> Option<u8> {
        let seconds = (self.arrival - now).max(0);
        (seconds < 3600).then_some((seconds / 60) as u8)
    }
}

pub struct Live {
    pub feed: Feed,
    pub station: Station,
    last_poll: i64,
}

impl Live {
    pub fn new(platform: Platform) -> Self {
        let mut live = Self {
            feed: Feed::new(platform),
            station: Station::new(),
            last_poll: 0,
        };
        live.poll();
        live
    }

    pub fn select(&mut self, platform: Platform, layout: Layout) {
        if self.feed.platform() != platform {
            self.feed.select(platform);
            self.last_poll = 0;
            self.poll();
            self.station.reset(layout);
        } else {
            self.station.set_layout(layout);
        }
    }

    pub fn poll(&mut self) {
        let now = Utc::now().timestamp();
        if self.last_poll != now {
            self.last_poll = now;
            self.feed.poll(now);
        }
    }

    pub fn advance(&mut self, dt: f64) {
        self.poll();
        self.station.update(dt, self.last_poll, &self.feed.trains);
    }
}

#[derive(Clone, Copy, PartialEq, Default)]
struct Indication {
    number: u8,
    minutes: u8,
    symbol: u8,
    blink: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Layout {
    Bilingual,
    TwoDepartures,
}

#[derive(Default)]
struct TwoDepartures {
    destinations: [String; 2],
    changing: [bool; 2],
    minutes: [Option<u8>; 2],
    flasher: Option<Machine>,
    symbol: u8,
}

impl TwoDepartures {
    fn update(&mut self, link: &mut Machine, dt: f64, now: i64, trains: &[Train], symbol: u8) {
        if let Some(flasher) = &mut self.flasher {
            flasher.advance(dt);
        }
        if link.busy() {
            return;
        }

        let minutes = std::array::from_fn(|row| trains.get(row)?.minutes(now));
        let refresh = link.elapsed() >= 120.;
        for (row, sent) in self.destinations.iter_mut().enumerate() {
            let name = trains.get(row).map_or("", |t| t.destination.as_str());
            self.changing[row] = name != sent;
            if self.changing[row] || refresh {
                link.transmit(Packet::text(row, &format!("  {name}"), '0', 'l'));
                name.clone_into(sent);
            }
        }
        if minutes != self.minutes || refresh {
            link.transmit(Packet::minutes(minutes));
            self.minutes = minutes;
        }

        // T cannot address the train glyphs. Let another copy of the ROM
        // flash them with E, then route its train panel to each due row.
        if minutes.contains(&Some(0)) {
            let flasher = self.flasher.get_or_insert_with(Machine::boot);
            if self.symbol != symbol || flasher.elapsed() >= 120. {
                flasher.set_departure(Packet::departure(0, 0, symbol, true));
                self.symbol = symbol;
            }
        } else {
            self.flasher = None;
            self.symbol = 0;
        }
    }

    fn overlay(&self, frame: &mut Display) {
        let (panels, _) = frame.info.as_chunks_mut::<24>();
        for (row, panel) in panels.iter_mut().enumerate() {
            // The name and time latch separately. Never pair a new name
            // with the previous departure's time during the transfer.
            if self.changing[row] {
                panel.fill(0);
            } else if self.minutes[row] == Some(0)
                && let Some(flasher) = &self.flasher
            {
                panel.copy_from_slice(&flasher.display().info[24..]);
            }
        }
    }
}

pub struct Station {
    link: Machine,
    downloaded: Vec<String>,
    sent: Indication,
    pub right: bool,
    two: Option<TwoDepartures>,
}

impl Station {
    pub fn new() -> Self {
        Self {
            link: Machine::boot(),
            downloaded: Vec::new(),
            sent: Indication::default(),
            right: false,
            two: None,
        }
    }

    pub fn layout(&self) -> Layout {
        if self.two.is_some() {
            Layout::TwoDepartures
        } else {
            Layout::Bilingual
        }
    }

    pub fn set_layout(&mut self, layout: Layout) {
        if self.layout() != layout {
            self.reset(layout);
        }
    }

    fn reset(&mut self, layout: Layout) {
        *self = Self {
            right: self.right,
            two: (layout == Layout::TwoDepartures).then(TwoDepartures::default),
            ..Self::new()
        };
    }

    pub fn drain_serial(&mut self) -> impl Iterator<Item = crate::machine::SerialByte> {
        self.link.drain_serial()
    }

    pub fn display(&self) -> Display {
        let mut frame = self.link.display().clone();
        if let Some(two) = &self.two {
            two.overlay(&mut frame);
        }
        frame
    }

    pub fn wake_after(&self) -> f64 {
        let delay = self.link.wake_after();
        if let Some(flasher) = self.two.as_ref().and_then(|two| two.flasher.as_ref()) {
            delay.min(flasher.wake_after())
        } else {
            delay
        }
    }

    fn destination(&mut self, name: &str) -> u8 {
        // D appends to EEPROM. Write a new pair only once per destination.
        let lines = match name {
            "Ruoholahti" => return 11,
            "Kamppi" => return 12,
            "Rautatientori" => return 13,
            "Hakaniemi" => return 15,
            "Sörnäinen" => return 16,
            "Kulosaari" => return 17,
            "Herttoniemi" => return 18,
            "Siilitie" => return 19,
            "Itäkeskus" => return 20,
            "Myllypuro" => return 21,
            "Kontula" => return 22,
            "Mellunmäki" => return 23,
            "Puotila" => return 24,
            "Rastila" => return 25,
            "Vuosaari" => return 26,
            "Tapiola" => ["  Tapiolaan", "  Till Hagalund"],
            "Kivenlahti" => ["    Kivenlahteen", "    Till Stensvik"],
            "Matinkylä" => ["   Matinkylään", "   Till Mattby"],
            // Like the EEPROM, use station names for intermediate stops.
            "Kalasatama" => [name, "Fiskehamnen"],
            "Helsingin yliopisto" => [name, "H:fors universitet"],
            "Lauttasaari" => [name, "Drumsö"],
            "Koivusaari" => [name, "Björkholmen"],
            "Keilaniemi" => [name, "Kägeludden"],
            "Aalto-yliopisto" => [name, "Aalto-univ."],
            "Urheilupuisto" => [name, "Idrottsparken"],
            "Niittykumpu" => [name, "Ängskulla"],
            "Finnoo" => [name, "Finno"],
            "Kaitaa" => [name, "Kaitans"],
            "Soukka" => [name, "Sökö"],
            "Espoonlahti" => [name, "Esboviken"],
            _ => [name, name],
        };
        if let Some(i) = self.downloaded.iter().position(|v| v == name) {
            return 50 + i as u8;
        }
        let number = 50 + self.downloaded.len() as u8;
        for (row, line) in lines.into_iter().enumerate() {
            self.link.transmit(Packet::record(number, row, line));
        }
        self.downloaded.push(name.to_owned());
        number
    }

    pub fn update(&mut self, dt: f64, now: i64, trains: &[Train]) {
        self.link.advance(dt);
        let symbol = if self.right { 5 } else { 4 };
        if let Some(two) = &mut self.two {
            return two.update(&mut self.link, dt, now, trains, symbol);
        }
        // Keep only the latest prediction while the controller is busy.
        if self.link.busy() {
            return;
        }
        let mut target = Indication::default();
        if let Some(train) = trains.first() {
            target.number = self.destination(&train.destination);
            if let Some(minutes) = train.minutes(now) {
                target.minutes = minutes;
                // Two car pairs, occupying the left or right part of the platform.
                target.symbol = symbol;
                target.blink = target.minutes == 0;
            }
        }

        // Let the ROM decrement between corrections. Refresh before its
        // three-minute watchdog recalls Ruoholahti (record 01).
        let mut expected = self.sent;
        let elapsed = self.link.elapsed();
        let minutes = (elapsed / MINUTE_SECONDS) as u8;
        expected.minutes = expected.minutes.saturating_sub(minutes);
        if target != expected || elapsed >= 120. {
            self.link.transmit(Packet::departure(
                target.number,
                target.minutes,
                target.symbol,
                target.blink,
            ));
            self.sent = target;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn train(destination: &str, arrival: i64) -> Train {
        Train {
            destination: destination.into(),
            arrival,
            realtime: false,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn text_modes_preserve_the_live_station_and_layout() {
        use crate::service::{Custom, Mode, Platform, Schedule, Source};

        let mut station = Station::new();
        station.set_layout(Layout::TwoDepartures);
        station.update(0., 0, &[train("Vuosaari", 210)]);
        station.update(5., 5, &[train("Vuosaari", 210)]);
        let display = station.display();
        assert_ne!(display, Display::default());
        let mut p = Platform::new(Schedule::default());
        p.source = Source::Hsl(Box::new(Live {
            feed: Feed::default(),
            station,
            last_poll: 0,
        }));
        p.start_scroll(&Custom::default());
        p.advance(3.);
        p.modem_text(&Custom::default());
        p.advance(5.);
        p.mode = Mode::Service;
        assert!(
            matches!(&p.source, Source::Hsl(live) if live.station.layout() == Layout::TwoDepartures)
        );
        assert_eq!(p.frame(), display);
    }

    #[test]
    fn eastbound_termini_use_the_bilingual_rom_records() {
        let mut station = Station::new();
        let mut rom = Machine::boot();
        for (name, number) in [("Mellunmäki", 23), ("Vuosaari", 26)] {
            station.update(0., 0, &[train(name, 210)]);
            station.update(4., 4, &[train(name, 210)]);
            assert_eq!(station.display(), rom.departure(number, 3, 4));
        }
    }

    #[test]
    fn two_departures_use_original_minutes_and_flash_only_the_due_row() {
        let mut station = Station::new();
        assert_eq!(station.layout(), Layout::Bilingual);
        station.set_layout(Layout::TwoDepartures);
        let trains = [train("Tapiola", 270), train("Matinkylä", 750)];
        let mut rom = Machine::boot();
        let lines = [
            rom.text(0, "  Tapiola", '0', 'l'),
            rom.text(1, "  Matinkylä", '0', 'l'),
        ];
        station.update(0., 0, &trains);
        station.update(5., 5, &trains);
        let frame = station.display();
        assert_eq!(frame.lines, lines);
        assert_eq!(frame.info[..24], rom.departure(0, 4, 0).info[..24]);
        assert_eq!(frame.info[24..], rom.departure(0, 12, 0).info[..24]);

        station.right = true;
        for now in 6..=210 {
            station.update(1., now, &trains);
        }
        station.update(1., 211, &trains);
        station.update(2., 213, &trains);
        let symbol = rom.departure(0, 0, 5).info;
        let next = rom.departure(0, 8, 0).info;
        let mut on = false;
        let mut off = false;
        for _ in 0..40 {
            station.update(0.1, 214, &trains);
            let frame = station.display();
            assert_eq!(frame.lines, lines);
            assert_eq!(frame.info[24..], next[..24]);
            if frame.info[..24] == symbol[24..] {
                on = true;
            } else {
                assert_eq!(frame.info[..24], [0; 24]);
                off = true;
            }
        }
        assert!(on && off);

        station.update(1., 271, &trains[1..]);
        station.update(2., 273, &trains[1..]);
        assert_eq!(station.display().info, [0; 48]);
        station.update(3., 276, &trains[1..]);
        assert_eq!(station.display().lines, [lines[1], [0; 96]]);
        assert_eq!(station.display().info, rom.departure(0, 7, 0).info);
        station.update(0., 276, &[]);
        station.update(5., 281, &[]);
        assert_eq!(station.display(), Display::default());
        station.set_layout(Layout::Bilingual);
        station.update(0., 281, &trains[1..]);
        station.update(5., 286, &trains[1..]);
        assert_eq!(
            station.display().lines[1],
            rom.text(1, "   Till Mattby", '0', 'l')
        );
        assert_eq!(station.display().info, rom.departure(0, 7, 5).info);
    }

    #[test]
    fn repeated_destinations_keep_separate_times_through_a_long_wait() {
        let mut station = Station::new();
        station.set_layout(Layout::TwoDepartures);
        let trains = [train("Kivenlahti", 3800), train("Kivenlahti", 4300)];
        let mut rom = Machine::boot();
        let line = rom.text(0, "  Kivenlahti", '0', 'l');
        for now in 0..=365 {
            station.update(1., now, &trains);
            if now >= 5 {
                assert_eq!(station.display().lines, [line; 2]);
            }
        }
        assert_eq!(station.display().info, rom.departure(0, 57, 0).info);
    }

    #[test]
    fn short_train_and_approach_use_the_8085_timer() {
        let mut station = Station::new();
        let mut reference = Machine::boot();
        let train = [train("Tapiola", 239)];
        station.update(0., 0, &train);
        assert_eq!(*station.link.display(), Display::default());
        station.update(4., 4, &train);
        let lines = [
            reference.text(0, "  Tapiolaan", '0', 'l'),
            reference.text(1, "  Till Hagalund", '0', 'l'),
        ];
        assert_eq!(station.link.display().lines, lines);
        assert_eq!(
            station.link.display().info,
            reference.departure(0, 3, 4).info
        );

        // A whole minute elapses with no further modem traffic.
        station.update(60.5, 64, &train);
        assert!(!station.link.busy());
        assert_eq!(
            station.link.display().info,
            reference.departure(0, 2, 4).info
        );
        station.update(60., 124, &train);
        assert!(station.link.busy());
        station.update(2., 126, &train);
        assert_eq!(
            station.link.display().info,
            reference.departure(0, 1, 4).info
        );

        station.update(54., 180, &train);
        station.update(1.9, 182, &train);
        let symbol = reference.departure(0, 0, 4).info;
        assert_eq!(station.link.display().info, symbol);
        assert_eq!(symbol[..24], [0; 24]);
        assert_eq!(
            symbol[24..].iter().map(|x| x.count_ones()).sum::<u32>(),
            230
        );
        // No host animation or even a call to Station::update during the blink.
        station.link.advance(1.56);
        assert_eq!(
            *station.link.display(),
            Display {
                lines,
                info: [0; 48]
            }
        );
        station.link.advance(1.37);
        assert_eq!(
            *station.link.display(),
            Display {
                lines,
                info: symbol
            }
        );
    }

    #[test]
    fn changing_predictions_do_not_back_up_on_the_modem() {
        let mut station = Station::new();
        let initial = [train("Tapiola", 130)];
        station.update(0., 0, &initial);
        for n in 0..30 {
            station.update(0.1, n / 10, &[train("Matinkylä", 110)]);
        }
        let latest = [train("Itäkeskus", 135)];
        station.update(1., 4, &latest);
        station.update(3., 7, &latest);
        assert_eq!(station.downloaded, ["Tapiola"]);
        assert_eq!(*station.link.display(), Machine::boot().departure(20, 2, 4));
        assert!(!station.link.busy());
    }

    #[test]
    fn message_pairs_survive_changes_and_long_gaps() {
        let mut station = Station::new();
        let mut reference = Machine::boot();
        let kivenlahti = [train("Kivenlahti", 7200)];
        let lines = [
            reference.text(0, "    Kivenlahteen", '0', 'l'),
            reference.text(1, "    Till Stensvik", '0', 'l'),
        ];
        station.update(0., 0, &kivenlahti);
        station.update(5., 5, &kivenlahti);
        for now in 6..=365 {
            station.update(1., now, &kivenlahti);
            assert_eq!(
                *station.link.display(),
                Display {
                    lines,
                    info: [0; 48]
                }
            );
        }
        station.right = true;
        station.update(2., 367, &[train("Matinkylä", 510)]);
        station.update(5., 372, &[train("Matinkylä", 510)]);
        assert_eq!(
            station.link.display().lines[0],
            reference.text(0, "   Matinkylään", '0', 'l')
        );
        assert_eq!(
            station.link.display().info,
            reference.departure(0, 2, 5).info
        );
        station.update(1., 373, &[train("Itäkeskus", 510)]);
        station.update(2., 375, &[train("Itäkeskus", 510)]);
        assert_eq!(*station.link.display(), reference.departure(20, 2, 5));
        station.update(1., 376, &kivenlahti);
        station.update(2.2, 378, &kivenlahti);
        assert_eq!(station.link.display().lines, lines);
        assert_eq!(station.downloaded.len(), 2);
        station.update(1., 379, &[]);
        station.update(2., 381, &[]);
        assert_eq!(*station.link.display(), Display::default());
    }
}
