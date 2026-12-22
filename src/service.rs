use crate::{
    live::Live,
    machine::{self, Display, Machine, Message, Packet},
    speech::{Phrase, Recording},
};
use chrono::{Local, Timelike};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub enum Clock {
    #[default]
    System,
    Manual {
        seconds: f64,
        speed: f64,
    },
}

impl Clock {
    pub fn seconds(self) -> f64 {
        match self {
            Self::System => Local::now().num_seconds_from_midnight() as f64,
            Self::Manual { seconds, .. } => seconds,
        }
    }

    pub fn advance(&mut self, dt: f64) {
        if let Self::Manual { seconds, speed } = self {
            *seconds = (*seconds + dt * *speed).rem_euclid(86400.);
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Custom {
    pub lines: [String; 2],
    pub font: char,
    pub alignment: char,
}

impl Default for Custom {
    fn default() -> Self {
        Self {
            lines: ["Daitaku Helios".into(), "WEIII!!".into()],
            font: '0',
            alignment: 'm',
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum Content {
    Stored(usize),
    // Older versions saved text and smooth scrolls as departures.
    Custom(Custom),
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Service {
    pub content: Content,
    pub minutes: u8,
    pub seconds: u8,
    pub train: u8,
    pub show_time: bool,
    pub blink: bool,
}

impl Default for Service {
    fn default() -> Self {
        let number = 5;
        let index = machine::messages()
            .iter()
            .position(|message| message.number == number)
            .expect("ROM missing service message 05");
        let mut service = Self {
            content: Content::Stored(index),
            minutes: 2,
            seconds: 30,
            train: 0,
            show_time: false,
            blink: true,
        };
        service.apply_message_display_defaults(number);
        service
    }
}

impl Service {
    pub fn apply_message_display_defaults(&mut self, number: u8) {
        let notice = (3..=8).contains(&number);
        self.show_time = !notice;
        if notice {
            self.train = 0;
        } else if self.train == 0 {
            self.train = 6;
        }
    }

    pub fn duration(&self) -> f64 {
        (f64::from(self.minutes) * 60. + f64::from(self.seconds)).max(1.)
    }
    pub fn phrase(&self, bank: &[Message]) -> Option<Phrase> {
        match self.content {
            Content::Stored(i) => Phrase::for_message(bank[i].number),
            Content::Custom(_) => None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Schedule {
    pub list: Vec<Service>,
    pub current: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub saved_text: Vec<Custom>,
    pub paused: bool,
    pub speed: f64,
    pub announce: bool,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            list: vec![Service::default()],
            current: 0,
            saved_text: Vec::new(),
            paused: false,
            speed: 1.,
            announce: false,
        }
    }
}

impl Schedule {
    fn separate_text(&mut self) {
        let before = self.list[..self.current]
            .iter()
            .filter(|s| matches!(s.content, Content::Stored(_)))
            .count();
        self.list.retain(|entry| match &entry.content {
            Content::Stored(_) => true,
            Content::Custom(text) => {
                if !self.saved_text.contains(text) {
                    self.saved_text.push(text.clone());
                }
                false
            }
        });
        if self.list.is_empty() {
            self.list.push(Service::default());
        }
        self.current = before % self.list.len();
    }

    pub fn active(&self) -> &Service {
        &self.list[self.current]
    }
    pub fn edit(&mut self) -> &mut Service {
        &mut self.list[self.current]
    }
    pub fn step(&mut self, direction: isize) {
        self.current =
            (self.current as isize + direction).rem_euclid(self.list.len() as isize) as usize;
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
pub enum Mode {
    #[default]
    Service,
    SmoothScroll {
        paused: bool,
    },
    Artwork,
    Direct,
    WaitingForModem,
    Blank,
    All,
    Boot(f64),
    Diagnostics(f64),
}

pub enum Source {
    Loop,
    Hsl(Box<Live>),
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    NowPlaying(Box<crate::music::Music>),
}

impl Source {
    pub fn is_loop(&self) -> bool {
        matches!(self, Self::Loop)
    }

    pub fn is_hsl(&self) -> bool {
        matches!(self, Self::Hsl(_))
    }
}

enum ModemText {
    Still { retry: Option<[Packet; 3]> },
    Scroll,
    Countdown,
}

pub struct Platform {
    pub bank: Vec<Message>,
    pub schedule: Schedule,
    pub source: Source,
    pub remaining: f64,
    pub mode: Mode,
    pub serial: crate::serial::Log,
    machine: Machine,
    link: Option<Machine>,
    custom_text: Option<ModemText>,
    pub rear: bool,
    pub art: Display,
    ticker: [Vec<u32>; 2],
    motion: f64,
}

impl Platform {
    pub fn new(mut schedule: Schedule) -> Self {
        let (machine, bank) = Machine::for_loop();
        if schedule.list.is_empty()
            || schedule.current >= schedule.list.len()
            || schedule.list.iter().any(|s| {
                matches!(s.content, Content::Stored(i) if i >= bank.len())
                    || s.train > 6
                    || s.minutes > 99
                    || s.seconds > 59
            })
        {
            schedule = Schedule::default();
        }
        schedule.separate_text();
        let mut platform = Self {
            bank,
            remaining: schedule.active().duration(),
            schedule,
            source: Source::Loop,
            serial: Default::default(),
            machine,
            link: None,
            custom_text: None,
            rear: false,
            art: Display::default(),
            mode: Mode::Boot(0.),
            ticker: Default::default(),
            motion: 0.,
        };
        platform.send_departure();
        platform
    }

    pub fn restart(&mut self) {
        self.source = Source::Loop;
        self.mode = Mode::Service;
        self.remaining = self.schedule.active().duration();
        self.send_departure();
    }

    fn minutes(&self) -> u8 {
        if self.schedule.active().show_time {
            (self.remaining / 60.).floor() as u8
        } else {
            0
        }
    }

    fn flashing(&self) -> bool {
        let service = self.schedule.active();
        service.blink && service.show_time && self.remaining < 60.
    }

    fn auto_phrase(&self) -> Option<Phrase> {
        if self.schedule.announce {
            self.schedule.active().phrase(&self.bank)
        } else {
            None
        }
    }

    fn blink_while_paused(&self) -> bool {
        self.flashing() && self.auto_phrase().is_none()
    }

    pub fn send_departure(&mut self) {
        self.machine
            .set_departure(self.departure(self.auto_phrase()));
    }

    pub fn announce(&mut self, phrase: Phrase) {
        self.machine.set_departure(self.departure(Some(phrase)));
        if !self.schedule.announce {
            // A second E with speech disabled disarms the ROM's half-minute repeats.
            self.machine.transmit(self.departure(None));
        }
    }

    fn departure(&self, phrase: Option<Phrase>) -> Packet {
        let service = self.schedule.active();
        let number = match service.content {
            Content::Stored(i) => self.bank[i].loop_key,
            Content::Custom(_) => 0,
        };
        Packet::departure_with_speech(
            [number; 2],
            self.minutes(),
            service.train,
            self.flashing(),
            phrase,
        )
    }

    pub fn start_scroll(&mut self, text: &Custom) {
        self.mode = Mode::SmoothScroll { paused: false };
        self.motion = 0.;
        for (row, line) in text.lines.iter().enumerate() {
            let tape = &mut self.ticker[row];
            tape.clear();
            if line.trim().is_empty() {
                continue;
            }
            // The ROM lays out one line per command. Join short runs for the marquee.
            let chars = line.chars().collect::<Vec<_>>();
            for part in chars.chunks(14) {
                let run = part.iter().collect::<String>();
                let rendered = Machine::scroll_tile(&run, text.font);
                let end = rendered.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
                tape.extend_from_slice(&rendered[..end]);
                tape.extend(std::iter::repeat_n(
                    0,
                    if run.ends_with(' ') { 4 } else { 1 },
                ));
            }
            tape.resize(tape.len().max(84) + 12, 0);
        }
    }

    pub fn modem_sign(&self) -> &Machine {
        self.link.as_ref().unwrap_or_else(|| Machine::initial())
    }

    pub fn direct(&mut self) -> &mut Machine {
        self.custom_text = None;
        self.mode = Mode::Direct;
        self.link.get_or_insert_with(Machine::boot)
    }

    pub fn wait_for_modem(&mut self) {
        self.rear = false;
        self.direct().wait_for_modem();
        self.mode = Mode::WaitingForModem;
    }

    pub fn modem_wait_seconds(&self) -> Option<u64> {
        if self.mode != Mode::WaitingForModem {
            return None;
        }
        let link = self.link.as_ref().unwrap();
        (!link.busy() && !link.fallback_active()).then(|| link.elapsed() as u64)
    }

    pub fn send_image(&mut self, frame: &Display) {
        self.rear = false;
        let link = self.direct();
        for packet in frame.modem_packets() {
            link.transmit(packet);
        }
    }

    pub fn showing_custom_text(&self) -> bool {
        self.mode == Mode::Direct && self.custom_text.is_some()
    }

    pub fn modem_text(&mut self, text: &Custom) {
        self.rear = false;
        let writes = [
            Packet::text(0, &text.lines[0], text.font, text.alignment),
            Packet::text(1, &text.lines[1], text.font, text.alignment),
            // T can leave a previous countdown and train on the front auxiliary panels.
            Packet::Write(b"3200400N".to_vec()),
        ];
        // After a departure the ROM can acknowledge a write and then skip it.
        let retry = self.link.is_some().then(|| writes.clone());
        let link = self.direct();
        for packet in writes {
            link.transmit(packet);
        }
        self.custom_text = Some(ModemText::Still { retry });
    }

    pub fn modem_scroll(&mut self, text: &Custom, fine: bool) {
        self.rear = false;
        let link = self.direct();
        link.transmit(Packet::text(1, &text.lines[1], text.font, text.alignment));
        link.repeat(Packet::marquee(&text.lines[0], fine));
        self.custom_text = Some(ModemText::Scroll);
    }

    pub fn modem_countdown(&mut self, lines: &[String; 2]) {
        self.rear = false;
        let link = self.direct();
        link.transmit(Packet::departure(0, 2, 6, false));
        // A rear clear leaves the train latched. S00 re-arms the minute redraw.
        link.transmit(Packet::Write(b"3300400N".to_vec()));
        for (row, line) in lines.iter().enumerate() {
            link.transmit(Packet::text(row, line, '0', 'l'));
        }
        link.transmit(Packet::Write(b"0200400S00".to_vec()));
        self.custom_text = Some(ModemText::Countdown);
    }

    pub fn take_reply(&mut self) -> Option<Result<Vec<u8>, &'static str>> {
        self.link.as_mut()?.take_reply()
    }

    pub fn next(&mut self, direction: isize) {
        self.schedule.step(direction);
        self.restart();
    }

    pub fn advance(&mut self, mut dt: f64) -> Option<Recording> {
        if let Mode::SmoothScroll { paused } = self.mode {
            if !paused {
                self.motion += dt;
            }
            return None;
        }
        if let Mode::Diagnostics(t) = self.mode {
            self.mode = Mode::Diagnostics(t + dt);
            return None;
        }
        if let Mode::Boot(t) = self.mode {
            let time = t + dt;
            self.serial.extend(Machine::boot_serial(t, time));
            if time < Machine::boot_duration() {
                self.mode = Mode::Boot(time);
                match &mut self.source {
                    Source::Hsl(live) => live.poll(),
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    Source::NowPlaying(music) => music.poll(),
                    Source::Loop => {}
                }
                return None;
            }
            self.mode = Mode::Service;
            dt = time - Machine::boot_duration();
        }
        if matches!(self.mode, Mode::Direct | Mode::WaitingForModem) {
            let link = self.link.as_mut().unwrap();
            let recording = link.advance(dt);
            self.serial.extend(link.drain_serial());
            if let Some(ModemText::Still { retry }) = &mut self.custom_text
                && !link.busy()
            {
                if let Some(writes) = retry.take() {
                    for packet in writes {
                        link.transmit(packet);
                    }
                } else if link.elapsed() >= 120. {
                    link.transmit(Packet::Write(b"0200400S".to_vec()));
                }
            }
            return recording;
        }
        match &mut self.source {
            Source::Hsl(live) => {
                live.advance(dt);
                self.serial.extend(live.station.drain_serial());
                return None;
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Source::NowPlaying(music) => {
                music.advance(dt);
                self.serial.extend(music.drain_serial());
                return None;
            }
            Source::Loop => {}
        }
        if self.mode != Mode::Service {
            return None;
        }
        self.advance_loop(dt);
        self.serial.extend(self.machine.drain_serial());
        self.machine.take_recording()
    }

    fn advance_loop(&mut self, dt: f64) {
        if self.schedule.paused {
            if self.blink_while_paused() {
                self.run_sign(dt);
            } else {
                self.machine.advance_pending(dt);
            }
            return;
        }

        let mut elapsed = dt * self.schedule.speed;
        let old_minutes = self.minutes();
        let was_flashing = self.flashing();
        let changed = elapsed >= self.remaining;
        if changed {
            self.machine.run_for(self.remaining);
            let period: f64 = self.schedule.list.iter().map(Service::duration).sum();
            elapsed = (elapsed - self.remaining) % period;
            self.schedule.step(1);
            while elapsed >= self.schedule.active().duration() {
                elapsed -= self.schedule.active().duration();
                self.schedule.step(1);
            }
            self.remaining = self.schedule.active().duration();
        }
        self.remaining -= elapsed;
        // Each spoken E restarts the handshake. Let the ROM decrement its own
        // minutes until the station needs to change the train's blink flag.
        let update = if self.auto_phrase().is_some() {
            was_flashing != self.flashing()
        } else {
            old_minutes != self.minutes()
        };
        if changed || update {
            // Start the transmission at the simulated boundary, even across a slow frame.
            let since_change = if self.schedule.active().show_time {
                elapsed.min(60. - self.remaining % 60.)
            } else {
                elapsed
            };
            self.machine.run_for(elapsed - since_change);
            self.send_departure();
            elapsed = since_change;
        }
        self.run_sign(elapsed);
    }

    fn run_sign(&mut self, dt: f64) {
        self.machine.run_for(dt);
        if !self.machine.busy() && self.machine.elapsed() >= 120. {
            self.machine.transmit(Packet::Write(b"0200400S".to_vec()));
        }
    }

    pub fn frame(&self) -> Display {
        match self.mode {
            Mode::Artwork => self.art.clone(),
            Mode::Direct | Mode::WaitingForModem => {
                self.link.as_ref().unwrap().face(self.rear).clone()
            }
            Mode::Diagnostics(t) => machine::probe::diagnostic_frame(t, self.rear),
            Mode::Blank => Display::default(),
            Mode::All => Display {
                lines: [[0x7fffff; 96]; 2],
                info: [0x7fffff; 48],
            },
            Mode::Boot(t) => Machine::boot_frame(t),
            Mode::Service => {
                match &self.source {
                    Source::Hsl(live) => return live.station.display(),
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    Source::NowPlaying(music) => return music.display(),
                    Source::Loop => {}
                }
                self.machine.display().clone()
            }
            Mode::SmoothScroll { .. } => {
                let mut result = Display::default();
                for (line, tape) in result.lines.iter_mut().zip(&self.ticker) {
                    if !tape.is_empty() {
                        let offset = (self.motion * 12.) as usize;
                        for (i, column) in line.iter_mut().enumerate() {
                            *column = tape[(offset + i) % tape.len()];
                        }
                    }
                }
                result
            }
        }
    }

    pub fn wake_after(&self) -> f64 {
        match self.mode {
            Mode::Boot(t) => Machine::next_boot_change(t) - t,
            Mode::Diagnostics(t) => machine::probe::diagnostic_delay(t),
            Mode::Direct | Mode::WaitingForModem => self.link.as_ref().unwrap().wake_after(),
            Mode::Service => {
                match &self.source {
                    Source::Hsl(live) => return live.station.wake_after(),
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    Source::NowPlaying(music) => return music.wake_after(),
                    Source::Loop => {}
                }
                if self.schedule.paused && !self.blink_while_paused() && !self.machine.busy() {
                    f64::INFINITY
                } else {
                    self.machine.wake_after() / self.schedule.speed
                }
            }
            _ => f64::INFINITY,
        }
    }

    pub fn has_scroll(&self) -> bool {
        matches!(self.mode, Mode::SmoothScroll { .. })
    }

    pub fn moving(&self) -> bool {
        self.mode == Mode::SmoothScroll { paused: false }
    }

    pub fn toggle_scroll(&mut self) {
        if let Mode::SmoothScroll { paused } = &mut self.mode {
            *paused = !*paused;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modem_silence_leaves_the_sign_blank_until_the_rom_recalls_record_01() {
        let mut p = Platform::new(Schedule {
            speed: 60.,
            ..Default::default()
        });
        p.restart();
        p.machine.advance_pending(3.);
        let service = p.frame();
        assert_ne!(service, Display::default());
        p.rear = true;
        p.wait_for_modem();
        assert_eq!(p.modem_wait_seconds(), None);
        p.advance(2.);
        assert_eq!(p.modem_wait_seconds(), Some(0));
        assert_eq!(p.frame(), Display::default());
        p.advance(150.);
        assert_eq!(p.modem_wait_seconds(), Some(150));
        assert_eq!(p.frame(), Display::default());
        p.advance(3.);
        assert_eq!(p.modem_wait_seconds(), None);
        let fallback = Machine::boot().departure(1, 0, 0);
        assert_eq!(p.frame(), fallback);
        p.wait_for_modem();
        p.advance(0.5);
        assert_eq!(p.frame(), fallback);
        assert_eq!(p.modem_wait_seconds(), None);
        p.advance(0.5);
        assert_eq!(p.frame().lines, [[0; 96], fallback.lines[1]]);
        p.advance(1.);
        assert_eq!(p.frame(), Display::default());
        assert_eq!(p.modem_wait_seconds(), Some(0));
        p.mode = Mode::Service;
        assert_eq!(p.modem_wait_seconds(), None);
        assert_eq!(p.frame(), service);
        assert_eq!(p.remaining, 150.);
    }

    #[test]
    fn waiting_stops_the_marquee_and_modem_contact_postpones_the_fallback() {
        let mut p = Platform::new(Schedule::default());
        p.direct().send(Packet::record(1, 0, "Closed"));
        p.modem_scroll(&Custom::default(), false);
        p.advance(2.);
        p.wait_for_modem();
        p.advance(120.);
        assert_eq!(p.frame(), Display::default());
        p.direct().transmit(Packet::text(0, "Notice", '0', 'l'));
        assert_eq!(p.modem_wait_seconds(), None);
        p.advance(60.);
        let mut reference = Machine::boot();
        assert_eq!(p.frame().lines[0], reference.text(0, "Notice", '0', 'l'));
        p.advance(130.);
        assert_eq!(p.frame().lines[0], reference.text(0, "Closed", '0', 'l'));
    }

    #[test]
    fn still_text_arrives_one_row_at_a_time_and_preserves_service() {
        let mut p = Platform::new(Schedule::default());
        p.restart();
        p.advance(5.);
        let service = p.frame();
        let remaining = p.remaining;
        p.rear = true;
        let text = Custom {
            lines: ["Café".into(), "Helsinki".into()],
            font: 's',
            alignment: 'r',
        };
        p.modem_text(&text);
        assert!(p.mode == Mode::Direct && !p.rear);
        p.advance(0.5);
        assert_eq!(p.frame(), Display::default());

        let mut reference = Machine::boot();
        let top = reference.text(0, "Café", 's', 'r');
        p.advance(1.);
        assert_eq!(p.frame().lines, [top, [0; 96]]);
        p.advance(2.);
        assert_eq!(
            p.frame().lines,
            [top, reference.text(1, "Helsinki", 's', 'r')]
        );
        assert!(!p.link.as_ref().unwrap().busy());
        p.mode = Mode::Service;
        assert_eq!(p.frame(), service);
        assert_eq!(p.remaining, remaining);
    }

    #[test]
    fn custom_modem_buttons_use_the_same_front_sign() {
        let text = Custom {
            lines: ["Café Helsinki".into(), "Kamppi".into()],
            alignment: 'l',
            ..Default::default()
        };
        let mut p = Platform::new(Schedule::default());
        p.rear = true;
        p.modem_scroll(&text, true);
        assert!(p.mode == Mode::Direct && !p.rear);
        p.advance(3.2);
        let initial = p.frame();
        assert_ne!(initial.lines[0], [0; 96]);
        assert_ne!(initial.lines[1], [0; 96]);
        p.advance(1.6);
        assert_eq!(initial.lines[0][6..], p.frame().lines[0][..90]);
        assert_eq!(initial.lines[1], p.frame().lines[1]);
        p.modem_countdown(&text.lines);
        assert_eq!(p.advance(10.), None);
        let mut reference = Machine::boot();
        let rows = [
            reference.text(0, &text.lines[0], '0', 'l'),
            reference.text(1, &text.lines[1], '0', 'l'),
        ];
        for minute in [2, 1, 0] {
            assert_eq!(p.frame().lines, rows);
            assert_eq!(p.frame().info, reference.departure(0, minute, 6).info);
            assert_eq!(p.advance(60.), None);
        }
    }

    #[test]
    fn still_text_uses_a_short_keepalive_without_resending_the_rows() {
        let mut p = Platform::new(Schedule::default());
        p.modem_text(&Custom::default());
        p.advance(5.);
        let message = p.frame();
        assert_ne!(message, Display::default());

        for _ in 0..5 {
            p.advance(120.);
            assert!(p.link.as_ref().unwrap().busy());
            // A status command finishes in 0.76 s. Rewriting the rows takes over 2 s.
            p.advance(1.);
            assert!(!p.link.as_ref().unwrap().busy());
            assert_eq!(p.frame(), message);
        }
    }

    #[test]
    fn still_text_replaces_a_marquee_until_the_next_station_command() {
        let mut p = Platform::new(Schedule::default());
        let text = Custom::default();
        p.modem_scroll(&text, false);
        p.advance(4.);
        p.modem_text(&text);
        p.advance(5.);
        p.advance(5.);
        assert!(!p.link.as_ref().unwrap().busy());
        let mut reference = Machine::boot();
        let top = reference.text(0, &text.lines[0], text.font, text.alignment);
        assert_eq!(p.frame().lines[0], top);

        p.direct().transmit(Packet::text(0, "Next", '0', 'l'));
        p.advance(125.);
        assert!(!p.link.as_ref().unwrap().busy());
        p.advance(5.);
        assert_eq!(p.frame().lines[0], reference.text(0, "Next", '0', 'l'));
    }

    #[test]
    fn still_text_clears_the_countdown_and_an_omitted_row() {
        let mut p = Platform::new(Schedule::default());
        p.modem_countdown(&Custom::default().lines);
        p.advance(8.);
        assert_ne!(p.frame().info, [0; 48]);
        assert_ne!(p.frame().lines[1], [0; 96]);

        p.modem_text(&Custom {
            lines: ["Closed".into(), String::new()],
            ..Default::default()
        });
        // At this phase the controller drops the lower write after acknowledging it.
        p.advance(3.);
        assert_ne!(p.frame().lines[1], [0; 96]);
        p.advance(4.);
        let mut expected = Display::default();
        expected.lines[0] = Machine::boot().text(0, "Closed", '0', 'm');
        assert_eq!(p.frame(), expected);
        p.advance(120.);
        p.advance(65.);
        assert_eq!(p.frame(), expected);
    }

    #[test]
    fn startup_detects_speech_on_the_first_probe_before_starting_service() {
        let mut p = Platform::new(Schedule::default());
        let mut last = 0.;
        for (t, lit) in [
            (1.289, 0),
            (1.291, 560), // ULAM-H0G
            (6.323, 560),
            (6.325, 0),
            (7.367, 0),
            (7.369, 274), // Test: SPA 2
            (9.500, 274),
            (9.501, 0),
            (10.259, 0),
        ] {
            assert_eq!(p.advance(t - last), None);
            assert!(matches!(p.mode, Mode::Boot(_)));
            let frame = p.frame();
            assert_eq!(
                frame.lines[0].iter().map(|x| x.count_ones()).sum::<u32>(),
                lit,
                "{t}"
            );
            assert_eq!(frame.lines[1], [0; 96]);
            assert_eq!(frame.info, [0; 48]);
            last = t;
            assert_eq!(p.remaining, 150.);
        }
        assert!((10.259..10.260).contains(&Machine::boot_duration()));
        p.advance(Machine::boot_duration() + 1. - last);
        assert!(p.mode == Mode::Service);
        assert_eq!(p.remaining, 149.);
        assert_eq!(p.frame(), Display::default());
        p.advance(2.);
        assert_eq!(p.frame(), Machine::boot().departure(5, 0, 0));
        assert_eq!(p.frame().info, [0; 48]);
    }

    fn ruoholahti_service() -> Service {
        Service {
            content: Content::Stored(
                machine::messages()
                    .iter()
                    .position(|message| message.number == 11)
                    .unwrap(),
            ),
            train: 6,
            show_time: true,
            ..Service::default()
        }
    }

    #[test]
    fn manual_switch_uses_the_modem_even_when_paused() {
        let mut p = Platform::new(Schedule {
            list: vec![Service::default(), ruoholahti_service()],
            paused: true,
            ..Default::default()
        });
        p.advance(Machine::boot_duration() + 3.);
        let original = p.frame();
        assert_eq!(original, Machine::boot().departure(5, 0, 0));
        p.next(1);
        p.advance(0.5);
        assert_eq!(p.frame(), original);
        p.advance(2.);
        assert_eq!(p.frame(), Machine::boot().departure(11, 2, 6));
        assert_eq!(p.remaining, 150.);
        p.next(-1);
        p.advance(2.5);
        assert_eq!(p.frame(), original);
    }

    #[test]
    fn message_08_revisions_redraw_over_the_modem() {
        let mut p = Platform::new(Schedule::default());
        p.advance(Machine::boot_duration() + 3.);
        let mut renderer = Machine::boot();
        for (i, message) in machine::messages().iter().enumerate() {
            if message.number != 8 {
                continue;
            }
            let previous = p.frame();
            p.schedule.edit().content = Content::Stored(i);
            p.restart();
            p.advance(0.5);
            assert_eq!(p.frame(), previous);
            p.advance(2.);
            for (row, text) in message.text.iter().enumerate() {
                assert_eq!(
                    p.frame().lines[row],
                    renderer.text(row, text, '0', 'l'),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn countdown_and_blink_without_speech() {
        let mut p = Platform::new(Schedule {
            list: vec![ruoholahti_service()],
            ..Default::default()
        });
        p.advance(Machine::boot_duration() + 2.);
        let two = p.frame();
        p.advance(29.);
        assert_eq!(p.frame(), two); // Minute correction still on the wire.
        p.advance(1.);
        assert_ne!(p.frame().info[..24], two.info[..24]);
        p.advance(60.);
        assert_eq!(p.frame().info[..24], [0; 24]);
        assert_eq!(p.frame().info[24..], two.info[24..]);
        p.advance(1.6);
        assert_eq!(p.frame().info, [0; 48]);
        p.advance(1.4);
        assert_eq!(p.frame().info[24..], two.info[24..]);
        assert_eq!(p.advance(30.), None);
        assert_eq!(p.advance(1.), None);
        p.advance(26.);
        assert_eq!(p.frame(), two);
    }

    #[test]
    fn manual_time_and_pause() {
        let mut clock = Clock::Manual {
            seconds: 86390.,
            speed: 2.,
        };
        clock.advance(10.);
        assert_eq!(clock.seconds(), 10.);
        let mut p = Platform::new(Schedule {
            paused: true,
            ..Default::default()
        });
        p.advance(9999.);
        assert_eq!(p.remaining, 150.);
        assert_eq!(p.frame(), Machine::boot().departure(5, 0, 0));
    }

    #[test]
    fn playlist_preserves_overrun_and_repeats() {
        let mut p = Platform::new(Schedule {
            list: vec![ruoholahti_service()],
            ..Default::default()
        });
        p.advance(Machine::boot_duration() + 2.);
        let original = p.frame();
        p.schedule.list.push(Service {
            content: Content::Stored(22),
            minutes: 1,
            seconds: 0,
            train: 5,
            ..Default::default()
        });
        p.advance(148. + 12.5);
        assert_eq!(p.schedule.current, 1);
        assert_eq!(p.remaining, 47.5);
        assert_ne!(p.frame().lines, original.lines);
        assert_eq!(p.frame().info[..24], [0; 24]);
        p.advance(47.5 + 210. * 12. + 2.);
        assert_eq!(p.frame(), original);
    }

    #[test]
    fn older_text_entries_remain_available_outside_the_departure_loop() {
        let text = Custom {
            lines: ["Old notice".into(), "Second row".into()],
            ..Default::default()
        };
        let old = Service {
            content: Content::Custom(text.clone()),
            ..Default::default()
        };
        let p = Platform::new(Schedule {
            list: vec![
                old.clone(),
                ruoholahti_service(),
                old.clone(),
                Service::default(),
            ],
            current: 2,
            ..Default::default()
        });
        assert!(p.schedule.list == [ruoholahti_service(), Service::default()]);
        assert_eq!(p.schedule.current, 1);
        assert!(p.schedule.saved_text == [text.clone()]);

        let p = Platform::new(Schedule {
            list: vec![old],
            ..Default::default()
        });
        assert!(p.schedule.active() == &Service::default());
        assert!(p.schedule.saved_text == [text]);
    }

    #[test]
    fn smooth_scroll_can_stop_and_resume_without_advancing_service() {
        let mut p = Platform::new(Schedule {
            list: vec![ruoholahti_service(), Service::default()],
            ..Default::default()
        });
        p.restart();
        p.machine.advance_pending(3.);
        let service = p.frame();
        assert_ne!(service, Display::default());
        p.start_scroll(&Custom {
            lines: ["Tervetuloa ".repeat(5), "Välkommen ".repeat(5)],
            ..Default::default()
        });
        p.advance(1.25);
        let frozen = p.frame().lines;
        p.toggle_scroll();
        assert!(p.has_scroll() && !p.moving());
        p.advance(3.);
        assert_eq!(p.frame().lines, frozen);
        assert_eq!(p.remaining, 150.);
        p.advance(p.remaining + 1.);
        assert_eq!(p.frame().lines, frozen);
        p.toggle_scroll();
        assert!(p.moving());
        assert_eq!(p.frame().lines, frozen);
        p.advance(1.);
        for (start, end) in frozen.iter().zip(p.frame().lines) {
            assert_ne!(start, &end);
            assert_eq!(start[12..], end[..84]);
        }
        p.mode = Mode::Service;
        assert_eq!(p.schedule.current, 0);
        assert_eq!(p.remaining, 150.);
        assert_eq!(p.frame(), service);
    }

    #[test]
    fn long_scroll_fills_both_rows() {
        let mut p = Platform::new(Schedule::default());
        p.start_scroll(&Custom {
            lines: ["Tervetuloa ".repeat(5), "Välkommen ".repeat(5)],
            ..Default::default()
        });
        let first = p.frame();
        p.advance(1.);
        for (start, end) in first.lines.iter().zip(p.frame().lines.iter()) {
            assert_ne!(start, end);
            assert_eq!(start[12..], end[..84]);
        }
    }
}
