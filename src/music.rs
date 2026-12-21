//! Read the session bus off the UI thread. Only T and N packets reach the sign.
use crate::machine::{Machine, Packet};
use dbus::{
    arg::{PropMap, prop_cast},
    blocking::{Connection, stdintf::org_freedesktop_dbus::Properties},
};
use icu_normalizer::{
    ComposingNormalizer,
    properties::{CanonicalCombiningClassMap, CanonicalDecomposition, Decomposed},
};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Track {
    status: String,
    lines: [String; 2],
    position: Option<f64>,
    length: Option<f64>,
    rate: f64,
}

fn seconds(properties: &PropMap, key: &str) -> Option<f64> {
    let micros = *prop_cast::<i64>(properties, key)?;
    (micros >= 0).then_some(micros as f64 / 1_000_000.)
}

impl Track {
    fn idle(status: impl Into<String>) -> Self {
        Self {
            status: status.into(),
            ..Self::default()
        }
    }

    fn read(player: &str, properties: &PropMap) -> Option<Self> {
        let state = prop_cast::<String>(properties, "PlaybackStatus")?;
        let rate = match state.as_str() {
            "Playing" => prop_cast::<f64>(properties, "Rate").copied().unwrap_or(1.),
            "Paused" => 0.,
            _ => return None,
        };
        let metadata = prop_cast::<PropMap>(properties, "Metadata")?;
        let title = prop_cast::<String>(metadata, "xesam:title")
            .cloned()
            .unwrap_or_default();
        let artists = prop_cast::<Vec<String>>(metadata, "xesam:artist")
            .map(|names| names.join(", "))
            .unwrap_or_default();
        Some(Self {
            status: format!("{state} · {player}"),
            lines: [title, artists],
            position: seconds(properties, "Position"),
            length: seconds(metadata, "mpris:length").filter(|&v| v > 0.),
            rate,
        })
    }

    fn times(&self, age: f64) -> [Option<u64>; 2] {
        // Measured time from sending T to the auxiliary LCD latch at 600 baud.
        let delay = if self.length.is_some() { 1.18 } else { 1.04 };
        let position = self.position.map(|p| {
            let at_latch = p + self.rate * (age + delay);
            at_latch.min(self.length.unwrap_or(f64::INFINITY))
        });
        // Each panel fits up to 999:59.
        [position, self.length].map(|time| time.filter(|&s| s < 60_000.).map(|s| s as u64))
    }
}

pub const PREFIX: &str = "org.mpris.MediaPlayer2.";
const TIMEOUT: Duration = Duration::from_millis(500);

fn read_bus(
    bus: &Connection,
    selected: Option<&str>,
    previous: &mut Option<String>,
) -> Result<(Vec<String>, Track), dbus::Error> {
    let daemon = bus.with_proxy("org.freedesktop.DBus", "/org/freedesktop/DBus", TIMEOUT);
    let (names,): (Vec<String>,) = daemon.method_call("org.freedesktop.DBus", "ListNames", ())?;
    let mut players: Vec<_> = names
        .iter()
        .filter_map(|name| name.strip_prefix(PREFIX).map(str::to_owned))
        .collect();
    players.sort_unstable();
    let track = current(&players, selected, previous, |name| {
        let player = bus.with_proxy(
            format!("{PREFIX}{name}"),
            "/org/mpris/MediaPlayer2",
            TIMEOUT,
        );
        let props = player.get_all("org.mpris.MediaPlayer2.Player").ok()?;
        Track::read(name, &props)
    });
    Ok((players, track))
}

fn current(
    players: &[String],
    selected: Option<&str>,
    previous: &mut Option<String>,
    mut read: impl FnMut(&str) -> Option<Track>,
) -> Track {
    // Keep the current player first when several apps have the same playback state.
    let mut candidates: Vec<_> = players
        .iter()
        .filter(|name| selected.is_none_or(|chosen| chosen == name.as_str()))
        .collect();
    candidates.sort_by_key(|name| Some(*name) != previous.as_ref());
    let mut paused = None;
    for &name in &candidates {
        if let Some(track) = read(name) {
            if track.rate != 0. {
                *previous = Some(name.clone());
                return track;
            }
            paused.get_or_insert((name, track));
        }
    }
    if let Some((name, track)) = paused {
        *previous = Some(name.clone());
        return track;
    }
    *previous = None;
    match selected {
        Some(name) if candidates.is_empty() => {
            Track::idle(format!("Waiting for {name} to connect"))
        }
        Some(name) => Track::idle(format!("Waiting for {name} to start playback")),
        None => Track::idle("Waiting for an MPRIS player to start playback"),
    }
}

struct Sample {
    track: Track,
    at: Instant,
}

#[derive(Default)]
struct Feed {
    selected: Option<String>,
    players: Vec<String>,
    latest: Option<Sample>,
}

fn listen(selected: Option<String>) -> Arc<Mutex<Feed>> {
    let feed = Arc::new(Mutex::new(Feed {
        selected,
        ..Feed::default()
    }));
    let receiver = Arc::downgrade(&feed);
    thread::spawn(move || {
        let mut connection = Connection::new_session();
        let mut previous = None;
        while let Some(slot) = receiver.upgrade() {
            let selected = slot.lock().unwrap().selected.clone();
            let result = match &connection {
                Ok(bus) => {
                    read_bus(bus, selected.as_deref(), &mut previous).map_err(|e| e.to_string())
                }
                Err(error) => Err(error.to_string()),
            };
            let (names, track) = result.unwrap_or_else(|error| {
                connection = Connection::new_session();
                (
                    vec![],
                    Track::idle(format!("Cannot read the session bus · {error} · retrying")),
                )
            });
            {
                let mut feed = slot.lock().unwrap();
                feed.players = names;
                if feed.selected != selected {
                    continue;
                }
                feed.latest = Some(Sample {
                    track,
                    at: Instant::now(),
                });
            }
            drop(slot);
            thread::sleep(Duration::from_millis(500));
        }
    });
    feed
}

const STEP: usize = 3;
const HOLD: f64 = 5.;
const INTERVAL: f64 = 2.5;

fn display_text(line: &str) -> Vec<char> {
    let line = line.replace(['\u{200b}', '\u{fe0e}', '\u{fe0f}'], "");
    let classes = CanonicalCombiningClassMap::new();
    let decomposition = CanonicalDecomposition::new();
    let mut text = Vec::new();
    // NFKC splits double primes and turns a standalone acute into a space and a mark.
    let chars = line.trim().chars().map(|c| match c {
        '″' | '‶' => '"',
        '´' => '\'',
        _ => c,
    });
    // Fold compatibility forms (e.g. fullwidth punctuation) and compose accents.
    for mut c in ComposingNormalizer::new_nfkc().normalize_iter(chars) {
        if classes.get_u8(c) != 0 {
            continue;
        }
        // Removing a mark from a symbol can reverse its meaning, e.g. ≠ becomes =.
        while c.is_alphabetic()
            && !matches!(c, 'Å' | 'Ä' | 'Ö' | 'Ü' | 'å' | 'ä' | 'ö' | 'ü' | 'é')
            && let Decomposed::Expansion(base, mark) = decomposition.decompose(c)
            && classes.get_u8(mark) != 0
        {
            c = base;
        }
        let replacement = match c {
            'Ø' => "O",
            'ø' => "o",
            'Æ' => "AE",
            'æ' => "ae",
            'Œ' => "OE",
            'œ' => "oe",
            'ẞ' => "SS",
            'ß' => "ss",
            'Ð' | 'Đ' => "D",
            'ð' | 'đ' => "d",
            'Þ' => "TH",
            'þ' => "th",
            'Ł' => "L",
            'ł' => "l",
            'ı' => "i",
            // The ROM uses these ASCII punctuation slots for accented letters.
            '[' | '{' => "(",
            ']' | '}' => ")",
            '\\' | '⁄' | '∕' => "/",
            '|' | '~' | '‐' | '‒' | '―' | '−' => "-",
            '^' | '`' | '′' | '‵' | 'ʼ' | '‹' | '›' | '‚' | '‛' => "'",
            '·' | '•' | '⋅' | '∙' | '‧' | '・' | '。' => ".",
            '«' | '»' | '„' | '‟' => "\"",
            '≠' => "!=",
            '≮' => ">=",
            '≯' => "<=",
            '♯' => "#",
            '♭' => "b",
            c if c.is_whitespace() => " ",
            _ => {
                text.push(c);
                continue;
            }
        };
        text.extend(replacement.chars());
    }
    text
}

#[derive(Default)]
struct Scroll {
    text: Vec<char>,
    start: usize,
    end: usize,
    visible: String,
    wait: f64,
}

impl Scroll {
    fn new(line: &str) -> Self {
        let mut row = Self {
            text: display_text(line),
            ..Self::default()
        };
        if !row.text.is_empty() {
            row.show(0);
        }
        row
    }

    fn show(&mut self, start: usize) {
        let rest = &self.text[start..];
        let mut window = vec![' '];
        window.extend(rest.iter().take(Packet::TEXT_LIMIT - 1));
        self.start = start;
        self.end = self.text.len();
        if rest.len() < Packet::TEXT_LIMIT && Machine::text_fits(&window) {
            self.visible = window.iter().collect();
        } else if start == 0 && Machine::text_fits(rest) {
            // Drop the left margin if that keeps the whole line still.
            self.visible = rest.iter().collect();
        } else {
            // Find the longest prefix the ROM can draw in one packet.
            let mut low = 1;
            let mut high = window.len() + 1;
            while high - low > 1 {
                let mid = (low + high) / 2;
                if Machine::text_fits(&window[..mid]) {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            self.end = start + low - 1;
            self.visible = window[..low].iter().collect();
        }
        self.wait = if start == 0 || self.end == self.text.len() {
            HOLD
        } else {
            INTERVAL
        };
    }

    fn due(&self) -> bool {
        self.wait <= 0. && (self.start > 0 || self.end < self.text.len())
    }

    fn step(&mut self) {
        if self.end == self.text.len() {
            self.show(0);
        } else {
            self.show(self.start + STEP);
        }
    }
}

fn panel(seconds: Option<u64>) -> String {
    match seconds {
        Some(s) => format!("{:3}:{:02}", s / 60, s % 60),
        None => String::new(),
    }
}

pub struct Music {
    pub link: Machine,
    feed: Arc<Mutex<Feed>>,
    sample: Sample,
    rows: [Scroll; 2],
    sent: [String; 2],
    last_was_scroll: bool,
    times: [Option<u64>; 2],
}

impl Music {
    pub fn new(selected: Option<String>) -> Self {
        Self::with_feed(listen(selected))
    }

    fn with_feed(feed: Arc<Mutex<Feed>>) -> Self {
        Self {
            link: Machine::boot(),
            feed,
            sample: Sample {
                track: Track::idle("Looking for MPRIS players…"),
                at: Instant::now(),
            },
            rows: Default::default(),
            last_was_scroll: false,
            sent: Default::default(),
            times: [None; 2],
        }
    }

    pub fn players(&self) -> Vec<String> {
        self.feed.lock().unwrap().players.clone()
    }

    pub fn select(&mut self, selected: Option<String>) {
        let mut feed = self.feed.lock().unwrap();
        if selected != feed.selected {
            feed.selected = selected;
            feed.latest = None;
        }
    }

    pub fn status(&self) -> &str {
        &self.sample.track.status
    }

    pub fn poll(&mut self) {
        let latest = self.feed.lock().unwrap().latest.take();
        if let Some(sample) = latest {
            if sample.track.lines != self.sample.track.lines {
                self.rows = sample.track.lines.each_ref().map(|line| Scroll::new(line));
            }
            self.sample = sample;
        }
    }

    fn send_row(&mut self, row: usize) {
        let text = &self.rows[row].visible;
        // ROM centring can take over five seconds for a single row.
        self.link.transmit(Packet::text(row, text, '0', 'l'));
        self.sent[row].clone_from(text);
    }

    pub fn advance(&mut self, dt: f64) {
        // Only run the ROM during transfers so its idle screen never replaces
        // the track or a blank display. Scrolling still uses real time.
        self.link.advance_pending(dt);
        for row in &mut self.rows {
            row.wait -= dt;
        }
        self.poll();
        if self.link.busy() {
            return;
        }

        let track = &self.sample.track;
        let blank = track.lines.iter().all(String::is_empty)
            && track.position.is_none()
            && track.length.is_none();
        let was_blank = self.sent.iter().all(String::is_empty) && self.times == [None; 2];
        if blank && !was_blank {
            self.link.transmit(Packet::parse("0200400N").unwrap());
            self.sent = Default::default();
            self.times = [None; 2];
            return;
        }

        // New metadata takes priority over scrolling the previous track.
        for row in 0..2 {
            if self.rows[row].visible != self.sent[row] {
                self.rows[row].wait = HOLD;
                self.send_row(row);
                return;
            }
        }

        // Move only when the modem is free. Give the time panel a turn
        // between steps, and take the most overdue row first.
        let times = track.times(self.sample.at.elapsed().as_secs_f64());
        if (!self.last_was_scroll || times == self.times)
            && let Some(row) = (0..2)
                .filter(|&i| self.rows[i].due())
                .min_by(|&a, &b| self.rows[a].wait.total_cmp(&self.rows[b].wait))
        {
            self.rows[row].step();
            self.send_row(row);
            self.last_was_scroll = true;
        } else if self.times != times {
            self.link.transmit(Packet::panels(times.map(panel)));
            self.times = times;
            self.last_was_scroll = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbus::arg::{RefArg, Variant};

    fn feed(latest: Option<Sample>) -> Arc<Mutex<Feed>> {
        Arc::new(Mutex::new(Feed {
            latest,
            ..Feed::default()
        }))
    }

    fn property(value: impl RefArg + 'static) -> Variant<Box<dyn RefArg>> {
        Variant(Box::new(value))
    }

    #[test]
    fn automatic_prefers_playing_and_keeps_the_current_player_on_ties() {
        let players = ["audacious".into(), "vlc".into()];
        let mut previous = None;
        let mut choose = |playing: &[&str]| {
            current(&players, None, &mut previous, |name| {
                Some(Track {
                    lines: [name.into(), String::new()],
                    rate: if playing.contains(&name) { 1. } else { 0. },
                    ..Track::default()
                })
            })
            .lines
        };
        assert_eq!(choose(&["vlc"])[0], "vlc");
        assert_eq!(choose(&["audacious", "vlc"])[0], "vlc");
        assert_eq!(choose(&[])[0], "vlc");
        assert_eq!(choose(&["audacious"])[0], "audacious");
        assert_eq!(choose(&["audacious", "vlc"])[0], "audacious");
    }

    #[test]
    fn returning_to_automatic_keeps_a_playing_selection_until_it_disappears() {
        let players = ["audacious".into(), "vlc".into()];
        let mut previous = None;
        let mut choose = |names: &[String], selected| {
            current(names, selected, &mut previous, |name| {
                Some(Track {
                    status: name.into(),
                    rate: 1.,
                    ..Track::default()
                })
            })
            .status
        };
        assert_eq!(choose(&players, None), "audacious");
        assert_eq!(choose(&players, Some("vlc")), "vlc");
        assert_eq!(choose(&players, None), "vlc");
        assert_eq!(choose(&players[..1], None), "audacious");
    }

    #[test]
    fn explicit_choice_only_reads_the_named_instance_and_waits_for_its_return() {
        let players = ["vlc.instance1".into(), "vlc.instance2".into()];
        let selected = Some("vlc.instance2");
        let mut previous = None;
        let mut paused = |players: &[String]| {
            current(players, selected, &mut previous, |name| {
                assert_eq!(name, "vlc.instance2");
                Some(Track {
                    lines: ["Night Train".into(), "Artist".into()],
                    ..Track::default()
                })
            })
        };
        assert_eq!(paused(&players).lines[0], "Night Train");
        let missing = paused(&players[..1]);
        assert!(missing.lines.iter().all(String::is_empty));
        assert!(missing.status.contains("vlc.instance2"));
        assert_eq!(paused(&players).lines[0], "Night Train");
        let stopped = current(&players, selected, &mut previous, |_| None);
        assert!(stopped.lines.iter().all(String::is_empty));
        assert!(stopped.status.contains("vlc.instance2"));
    }

    #[test]
    fn metadata_and_position_at_latch() {
        let metadata = PropMap::from([
            ("xesam:title".into(), property("Lähtö".to_owned())),
            (
                "xesam:artist".into(),
                property(vec!["Åke".to_owned(), "Örjan".to_owned()]),
            ),
            ("mpris:length".into(), property(375_600_000_i64)),
        ]);
        let mut properties = PropMap::from([
            ("PlaybackStatus".into(), property("Playing".to_owned())),
            ("Metadata".into(), property(metadata)),
            ("Position".into(), property(74_800_000_i64)),
        ]);
        let read = |props: &PropMap| Track::read("test", props).unwrap();
        let track = read(&properties);
        assert_eq!(track.lines, ["Lähtö", "Åke, Örjan"]);
        assert_eq!(track.times(0.1), [Some(76), Some(375)]);
        assert_eq!(track.times(400.), [Some(375), Some(375)]);
        properties.insert("Rate".into(), property(2.0_f64));
        assert_eq!(read(&properties).times(0.1), [Some(77), Some(375)]);
        properties.insert("PlaybackStatus".into(), property("Paused".to_owned()));
        assert_eq!(read(&properties).times(30.), [Some(74), Some(375)]);
        properties.remove("Position");
        assert_eq!(read(&properties).times(0.), [None, Some(375)]);
        properties.insert("PlaybackStatus".into(), property("Stopped".to_owned()));
        assert!(Track::read("test", &properties).is_none());
    }

    #[test]
    fn playback_uses_base_letters_for_unsupported_accents() {
        let source = feed(Some(Sample {
            track: Track {
                lines: ["Oxygène".into(), "Équinoxe".into()],
                ..Track::default()
            },
            at: Instant::now(),
        }));
        let mut music = Music::with_feed(source);
        music.advance(0.);
        music.advance(2.);
        music.advance(2.);
        let mut rom = Machine::boot();
        assert_eq!(
            music.link.display().lines,
            [
                rom.text(0, " Oxygene", '0', 'l'),
                rom.text(1, " Equinoxe", '0', 'l'),
            ]
        );
    }

    #[test]
    fn accents_take_no_extra_space_and_preserve_native_letters() {
        for (tag, expected) in [
            ("A\u{30a}ke, O\u{308}rjan", " Åke, Örjan"),
            ("Cafe\u{301} del Mar", " Café del Mar"),
            ("ÅÄÖ åäö Ǻ ǻ", " ÅÄÖ åäö Å å"),
            ("Beyoncé, Tiësto", " Beyoncé, Tiesto"),
            ("Ü, u\u{308}", " Ü, ü"),
            ("São, ệ, x\u{301}", " Sao, e, x"),
        ] {
            assert_eq!(Scroll::new(tag).visible, expected, "{tag}");
        }
    }

    #[test]
    fn zero_width_spaces_do_not_affect_spacing_or_accents() {
        let row = Scroll::new("\u{200b} A\u{200b}\u{30a}k\u{200b}e\u{a0}\u{200b} Ö \u{200b}");
        assert_eq!(row.visible, " Åke  Ö");
        assert!(Scroll::new("\u{200b}").visible.is_empty());
    }

    #[test]
    fn playback_substitutions_preserve_case_and_negation() {
        for (tag, expected) in [
            ("Øø Ææ ßẞ Ðð Þþ", "Oo AEae ssSS Dd THth"),
            ("Œœ Łł Đđ ı", "OEoe Ll Dd i"),
            ("Ǿǿ Ǽǽ", "Oo AEae"),
            ("«Été…»\u{a0}‹live›", "\"Eté...\" 'live'"),
            ("‐‑− ≠ ≮ ≯", "--- != >= <="),
            ("F♯ B♭", "F# Bb"),
        ] {
            assert_eq!(
                display_text(tag).iter().collect::<String>(),
                expected,
                "{tag}"
            );
        }
    }

    #[test]
    fn playback_normalizes_compatibility_punctuation() {
        for (tag, expected) in [
            ("\u{2024} ‥ … ﹒ ．", ". .. ... . ."),
            ("‼ ⁇ ⁈ ⁉️", "!! ?? ?! !?"),
            ("⁺⁼⁽⁾ ₊₌₍₎ ⩴ ⩵ ⩶ ﬩", "+=() +=() ::= == === +"),
            ("︐︓︔︕︖ ︙ ︰ ︳︴︵︶﹍﹎﹏", ",:;!? ... .. __()___"),
            ("﹐﹔﹕﹖﹗﹙﹚﹟﹠﹡﹢﹣﹤﹥﹦﹩﹪﹫", ",;:?!()#&*+-<>=$%@"),
            (
                "！＂＃＄％＆＇（）＊＋，－／：；＜＝＞？＠＿",
                "!\"#$%&'()*+,-/:;<=>?@_",
            ),
            ("·•⋅ ′″ ‵‶ ´", "... '\" '\" '"),
            ("［Ｌｉｖｅ］｜Ｔ３", "(Live)-T3"),
        ] {
            assert_eq!(
                display_text(tag).iter().collect::<String>(),
                expected,
                "{tag}"
            );
        }
    }

    #[test]
    fn playback_combines_new_mappings_with_the_packet_encoder() {
        let mut rom = Machine::boot();
        for (tag, expected) in [
            ("Theo - t3\u{2024}gg", " Theo - t3.gg"),
            ("[Live] | {Mix}", " (Live) - (Mix)"),
            ("\\ ^ ` ~", " / ' ' -"),
            ("ÄÖÅÜ äöåü é", " ÄÖÅÜ äöåü é"),
            ("„L’été…“ — Björk", " \"L'été...\" - Björk"),
            ("♪♫♬ 🎵 東京 Ω", " ??? ? ?? ?"),
        ] {
            let row = Scroll::new(tag);
            assert_eq!(
                rom.text(0, &row.visible, '0', 'l'),
                rom.text(0, expected, '0', 'l'),
                "{tag}"
            );
        }
    }

    #[test]
    fn scroll_measures_accent_spacing() {
        // Without the spacing controls the ROM would fit 20 letters in the first window.
        let mut row = Scroll::new(&"é.".repeat(13));
        for (start, end) in [(0, 18), (3, 22), (6, 24), (9, 26)] {
            assert_eq!((row.start, row.end), (start, end));
            let Packet::Write(body) = Packet::text(0, &row.visible, '0', 'l') else {
                unreachable!()
            };
            // One margin, then one gap between each pair, even past byte 32.
            assert_eq!(body.len() - 8, 2 * (end - start));
            assert_eq!(body.last(), Some(&b'.'));
            row.step();
        }
        assert_eq!(row.start, 0);
    }

    #[test]
    fn scroll_measures_expanded_letters_and_punctuation() {
        let mut row = Scroll::new(&format!("{}Æ…", "W".repeat(18)));
        assert!(row.end < row.text.len());
        row.step();
        assert_eq!(row.visible, format!(" {}AE..", "W".repeat(15)));
        row.step();
        assert_eq!(row.visible, format!(" {}AE...", "W".repeat(12)));
        assert_eq!(row.end, row.text.len());
    }

    #[test]
    fn fitting_metadata_stays_still_past_the_scroll_delay() {
        let source = feed(Some(Sample {
            track: Track {
                lines: [
                    "Hope There’s Someone".into(),
                    "Signals from outer space".into(),
                ],
                ..Track::default()
            },
            at: Instant::now(),
        }));
        let mut music = Music::with_feed(source);
        let mut rom = Machine::boot();
        let lines = [
            rom.text(0, " Hope There’s Someone", '0', 'l'),
            rom.text(1, " Signals from outer space", '0', 'l'),
        ];
        music.advance(0.);
        music.advance(2.);
        music.advance(2.);
        for _ in 0..3 {
            music.advance(HOLD);
            assert!(!music.link.busy());
            assert_eq!(music.link.display().lines, lines);
        }
    }

    #[test]
    fn wide_letters_can_use_the_margin_but_must_not_be_clipped() {
        let mut exact = Scroll::new(&"W".repeat(20));
        exact.wait = 0.;
        assert_eq!(exact.visible, "W".repeat(20));
        assert!(!exact.due());
        let mut long = Scroll::new(&"W".repeat(21));
        long.wait = 0.;
        assert_eq!(long.visible, format!(" {}", "W".repeat(19)));
        assert!(long.due());
    }

    #[test]
    fn short_rows_stay_put_and_long_rows_reach_the_last_character() {
        let short = Scroll::new("  Lähtö  ");
        assert_eq!(short.visible, " Lähtö");
        let mut row = Scroll::new("ÅBCDEFGHIJKLMNOPQRSTUVWXYZÄÖ");
        for (text, wait) in [
            (" ÅBCDEFGHIJKLMNOPQRSTUV", HOLD),
            (" DEFGHIJKLMNOPQRSTUVWXYZ", INTERVAL),
            (" GHIJKLMNOPQRSTUVWXYZÄÖ", HOLD),
            (" ÅBCDEFGHIJKLMNOPQRSTUV", HOLD),
        ] {
            assert_eq!(row.visible, text);
            assert_eq!(row.wait, wait);
            row.step();
        }
    }

    #[test]
    fn scroll_updates_only_the_long_row_without_a_time_source() {
        let source = feed(Some(Sample {
            track: Track {
                lines: ["Signals from outer space tonight".into(), "Artist".into()],
                ..Track::default()
            },
            at: Instant::now(),
        }));
        let mut music = Music::with_feed(source);
        let mut rom = Machine::boot();
        let first = rom.text(0, " Signals from outer space ", '0', 'l');
        let second = rom.text(0, " nals from outer space", '0', 'l');
        let artist = rom.text(1, " Artist", '0', 'l');
        music.advance(0.);
        music.advance(2.);
        music.advance(2.);
        assert_eq!(music.link.display().lines, [first, artist]);
        assert!(!music.link.busy());
        music.advance(1.);
        assert!(music.link.busy());
        assert_eq!(music.link.display().lines, [first, artist]);
        music.advance(2.);
        assert_eq!(music.link.display().lines, [second, artist]);
        assert_eq!(music.link.display().info, [0; 48]);
        assert!(!music.link.busy());
    }

    #[test]
    fn both_rows_scroll_without_starving_the_clock_or_skipping_a_step() {
        let source = feed(None);
        let mut music = Music::with_feed(source.clone());
        let mut starts = [0; 2];
        let mut changes = [0; 2];
        let mut last_time = 0;
        for tick in 0..=250 {
            if tick % 5 == 0 {
                source.lock().unwrap().latest = Some(Sample {
                    track: Track {
                        lines: [
                            "The long and winding road to Helsinki".into(),
                            "Åke Österman, The Midnight Orchestra".into(),
                        ],
                        position: Some(tick as f64 / 10.),
                        length: Some(240.),
                        ..Track::default()
                    },
                    at: Instant::now(),
                });
            }
            music.advance(0.1);
            for (row, scroll) in music.rows.iter().enumerate() {
                if starts[row] != scroll.start {
                    assert_eq!(scroll.start, starts[row] + STEP);
                    starts[row] = scroll.start;
                    changes[row] += 1;
                }
            }
            if let Some(position) = music.times[0] {
                assert!(position - last_time <= 4);
                last_time = position;
            }
        }
        assert!(changes.iter().all(|&count| count >= 3));
        assert!(last_time >= 21);

        source.lock().unwrap().latest = Some(Sample {
            track: Track {
                lines: ["New track".into(), "New artist".into()],
                ..Track::default()
            },
            at: Instant::now(),
        });
        for _ in 0..4 {
            music.advance(2.);
        }
        let mut rom = Machine::boot();
        assert_eq!(
            music.link.display().lines,
            [
                rom.text(0, " New track", '0', 'l'),
                rom.text(1, " New artist", '0', 'l'),
            ]
        );
        assert_eq!(music.link.display().info, [0; 48]);
    }

    #[test]
    fn waiting_for_the_modem_keeps_now_playing_available() {
        use crate::service::{Mode, Platform, Schedule, Source};

        let music = Music::with_feed(feed(None));
        let mut platform = Platform::new(Schedule::default());
        platform.source = Source::Mpris(Box::new(music));
        platform.wait_for_modem();
        platform.advance(185.);
        assert_eq!(platform.frame(), Machine::boot().departure(1, 0, 0));
        platform.mode = Mode::Service;
        assert!(matches!(platform.source, Source::Mpris(_)));
        assert_eq!(platform.frame(), crate::machine::Display::default());
    }

    #[test]
    fn stays_blank_across_long_gaps_until_playback_starts() {
        let source = feed(None);
        let mut music = Music::with_feed(source.clone());
        for dt in [165., 3600., 86_400.] {
            music.advance(dt);
            assert_eq!(*music.link.display(), crate::machine::Display::default());
            assert!(!music.link.busy());
        }

        source.lock().unwrap().latest = Some(Sample {
            track: Track {
                lines: ["New track".into(), "Artist".into()],
                position: Some(0.),
                rate: 1.,
                ..Track::default()
            },
            at: Instant::now(),
        });
        music.advance(0.);
        for _ in 0..3 {
            music.advance(2.);
        }
        let mut rom = Machine::boot();
        assert_eq!(
            music.link.display().lines,
            [
                rom.text(0, " New track", '0', 'l'),
                rom.text(1, " Artist", '0', 'l'),
            ]
        );
        assert_ne!(music.link.display().info, [0; 48]);
    }

    #[test]
    fn modem_latches_text_and_times_and_clears_on_stop() {
        let source = feed(None);
        let mut music = Music::with_feed(source.clone());
        let update = |track| {
            source.lock().unwrap().latest = Some(Sample {
                track,
                at: Instant::now(),
            })
        };
        let paused = |position| Track {
            lines: ["Lähtö".into(), "Åke, Örjan".into()],
            position,
            length: Some(754.),
            ..Track::default()
        };
        let mut rom = Machine::boot();
        let title = rom.text(0, " Lähtö", '0', 'l');
        let artists = rom.text(1, " Åke, Örjan", '0', 'l');
        let elapsed = rom.text(0, "  0:00", 'n', 'l');
        let length = rom.text(0, " 12:34", 'n', 'l');
        update(paused(Some(0.)));
        music.advance(0.);
        music.advance(0.5);
        assert_eq!(*music.link.display(), crate::machine::Display::default());
        music.advance(1.5);
        assert_eq!(music.link.display().lines, [title, [0; 96]]);
        music.advance(2.);
        assert_eq!(music.link.display().lines, [title, artists]);
        music.advance(1.17);
        assert_eq!(music.link.display().info, [0; 48]);
        music.advance(0.02);
        assert_eq!(music.link.display().info[..24], elapsed[..24]);
        assert_eq!(music.link.display().info[24..], length[..24]);

        let frame = music.link.display().clone();
        for _ in 0..200 {
            music.advance(1.);
            assert_eq!(music.link.display(), &frame);
        }
        for dt in [165., 190., 86_400.] {
            music.advance(dt);
            assert_eq!(music.link.display(), &frame);
            assert!(!music.link.busy());
        }
        update(paused(Some(90.)));
        music.advance(0.);
        update(paused(Some(120.)));
        music.advance(0.5);
        update(paused(Some(191.)));
        music.advance(1.);
        music.advance(1.5);
        assert_eq!(
            music.link.display().info[..24],
            rom.text(0, "  3:11", 'n', 'l')[..24]
        );
        assert!(!music.link.busy());
        update(paused(None));
        music.advance(0.);
        music.advance(2.);
        assert_eq!(music.link.display().info[..24], [0; 24]);
        assert_eq!(music.link.display().info[24..], length[..24]);
        update(Track::default());
        music.advance(0.);
        // The gap starts while the clear command is still in flight.
        music.advance(3600.);
        assert_eq!(*music.link.display(), crate::machine::Display::default());
        assert!(!music.link.busy());
    }
}
