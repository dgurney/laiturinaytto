//! Read desktop players off the UI thread. Only T and N packets reach the sign.
#[cfg_attr(target_os = "linux", path = "music/mpris.rs")]
#[cfg_attr(target_os = "macos", path = "music/macos.rs")]
mod backend;

use crate::machine::{Display, Machine, Packet};
use backend::Reader;
pub use backend::player_name;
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

impl Track {
    fn new(
        player: &str,
        lines: [String; 2],
        position: Option<f64>,
        length: Option<f64>,
        rate: f64,
    ) -> Self {
        let state = if rate == 0. { "Paused" } else { "Playing" };
        Self {
            status: format!("{state} · {player}"),
            lines,
            position: position.filter(|&s| s >= 0.),
            length: length.filter(|&s| s > 0.),
            rate,
        }
    }

    fn idle(status: impl Into<String>) -> Self {
        Self {
            status: status.into(),
            ..Self::default()
        }
    }

    fn times(&self, age: f64) -> [Option<u64>; 2] {
        // Each panel fits up to 999:59.
        let seconds = |s: f64| (s < 60_000.).then_some(s as u64);
        let length = self.length.and_then(seconds);
        let position = self.position.and_then(|p| {
            let now = p + self.rate * age;
            // Measured time from sending the T packet to the LCD update at 600 baud.
            let delay = match length {
                Some(..600) => 1.133,
                Some(_) => 1.18,
                None if now < 600. => 0.988,
                None => 1.01,
            };
            seconds((now + self.rate * delay).min(self.length.unwrap_or(f64::INFINITY)))
        });
        [position, length]
    }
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
        None => Track::idle("Waiting for a player to start playback"),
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

const POLL_INTERVAL: Duration = Duration::from_millis(500);

fn listen(selected: Option<String>) -> Arc<Mutex<Feed>> {
    let feed = Arc::new(Mutex::new(Feed {
        selected,
        ..Feed::default()
    }));
    let receiver = Arc::downgrade(&feed);
    thread::spawn(move || {
        let mut reader = None;
        let mut previous = None;
        while let Some(slot) = receiver.upgrade() {
            let players = match &mut reader {
                Some(source) => Ok(source),
                None => Reader::connect().map(|source| reader.insert(source)),
            }
            .and_then(|source| source.players().map(|names| (source, names)));
            let selected = slot.lock().unwrap().selected.clone();
            let (names, track) = match players {
                Ok((source, mut names)) => {
                    names.sort_unstable();
                    let track = current(&names, selected.as_deref(), &mut previous, |name| {
                        source.track(name)
                    });
                    (names, track)
                }
                Err(error) => {
                    reader = None;
                    (vec![], Track::idle(format!("{error} · retrying")))
                }
            };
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
            if reader.is_none() {
                thread::sleep(Duration::from_secs(5));
            } else if cfg!(target_os = "linux") {
                thread::sleep(POLL_INTERVAL);
            }
        }
    });
    feed
}

const STEP: usize = 3;
const HOLD: f64 = 5.;
const REPEAT_HOLD: f64 = 30.;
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
            // End on a word boundary unless that leaves much of the row empty.
            let fit = low - 1;
            let count = rest[..=fit]
                .iter()
                .rposition(|&c| c == ' ')
                .filter(|&i| i * 3 >= fit * 2)
                .unwrap_or(fit);
            self.end = start + count;
            self.visible = window[..=count].iter().collect();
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
            return;
        }
        // Prefer word starts in the first half. Skip steps that reveal no new text.
        let end = self.end;
        while self.end <= end {
            let visible = &self.text[self.start..self.end];
            let shift = visible
                .windows(2)
                .take(visible.len() / 2)
                .position(|pair| pair[0] == ' ' && pair[1] != ' ')
                .map_or(STEP, |i| i + 1);
            self.show(self.start + shift);
        }
    }
}

fn time_packet(times: [Option<u64>; 2]) -> Packet {
    // The spaced layout centres M:SS with one space. Longer times need the
    // normal layout so the digits fit within each 24-column module.
    let (font, width) = if times.iter().flatten().all(|&s| s < 600) {
        ('s', 2)
    } else {
        ('n', 3)
    };
    let [mut text, duration] = times.map(|value| match value {
        Some(s) => format!("{:width$}:{:02}", s / 60, s % 60),
        None => String::new(),
    });
    if !duration.is_empty() {
        text.push('\t');
        text.push_str(&duration);
    }
    Packet::text(2, &text, font, 'l')
}

pub struct Music {
    link: Machine,
    feed: Arc<Mutex<Feed>>,
    sample: Sample,
    rows: [Scroll; 2],
    sent: [String; 2],
    clock_writes_due: u8,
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
                track: Track::idle("Looking for media players…"),
                at: Instant::now(),
            },
            rows: Default::default(),
            sent: Default::default(),
            clock_writes_due: 0,
            times: [None; 2],
        }
    }

    pub fn drain_serial(&mut self) -> impl Iterator<Item = crate::machine::SerialByte> {
        self.link.drain_serial()
    }

    pub fn display(&self) -> Display {
        self.link.display().clone()
    }

    pub fn wake_after(&self) -> f64 {
        if self.link.busy() { 0. } else { f64::INFINITY }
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
        self.advance_at(dt, Instant::now());
    }

    fn advance_at(&mut self, dt: f64, now: Instant) {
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

        let age = now.duration_since(self.sample.at).as_secs_f64();
        let times = self.sample.track.times(age);
        if times == [None; 2]
            && self.rows.iter().all(|row| row.visible.is_empty())
            && (self.times != times || self.sent.iter().any(|text| !text.is_empty()))
        {
            self.link.transmit(Packet::parse("0200400N").unwrap());
            self.sent = Default::default();
            self.times = times;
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

        // Leave the link to the timer for three updates between scroll steps.
        // Paused players and streams without positions can scroll at full speed.
        let clock_first = self.clock_writes_due > 0 || self.sample.track.rate == 0.;
        if (!clock_first || times == self.times)
            && let Some(row) = (0..2)
                .filter(|&i| self.rows[i].due())
                .min_by(|&a, &b| self.rows[a].wait.total_cmp(&self.rows[b].wait))
        {
            self.rows[row].step();
            if self.rows[row].start == 0 && self.sample.track.rate != 0. && times[0].is_some() {
                self.rows[row].wait = REPEAT_HOLD;
            }
            if self.rows[row].visible != self.sent[row] {
                self.send_row(row);
                self.clock_writes_due = 3;
                return;
            }
        }
        if times != self.times {
            self.link.transmit(time_packet(times));
            self.times = times;
            self.clock_writes_due = self.clock_writes_due.saturating_sub(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(latest: Option<Sample>) -> Arc<Mutex<Feed>> {
        Arc::new(Mutex::new(Feed {
            latest,
            ..Feed::default()
        }))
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
    fn scroll_keeps_words_in_view_while_revealing_the_rest_of_the_title() {
        let mut row = Scroll::new("The long and winding road to Helsinki");
        for expected in [
            " The long and winding road",
            " long and winding road to",
            " winding road to Helsinki",
        ] {
            assert_eq!(row.visible, expected);
            row.step();
        }
        assert_eq!(row.start, 0);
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
        let first = rom.text(0, " Signals from outer space", '0', 'l');
        let second = rom.text(0, " outer space tonight", '0', 'l');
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
    fn a_pause_takes_priority_over_a_due_scroll_and_a_new_track_replaces_it() {
        let source = feed(None);
        let mut music = Music::with_feed(source.clone());
        let start = Instant::now();
        let title = "Signals from outer space tonight";
        let update = |at, title: &str, position, rate| {
            source.lock().unwrap().latest = Some(Sample {
                track: Track::new("test", [title.into(), String::new()], position, None, rate),
                at: start + Duration::from_secs(at),
            });
        };
        update(0, title, Some(0.), 1.);
        music.advance_at(0., start);
        music.advance_at(2., start + Duration::from_secs(2));
        update(10, title, Some(10.), 0.);
        music.advance_at(8., start + Duration::from_secs(10));
        music.advance_at(1., start + Duration::from_secs(11));
        assert_eq!(
            music.display().info[..24],
            Machine::boot().text(0, " 0:10", 's', 'l')[..24]
        );
        assert_eq!(music.sent[0], " outer space tonight");
        update(12, "New track", None, 0.);
        for at in [13, 15, 17] {
            music.advance_at(2., start + Duration::from_secs(at));
        }
        assert_eq!(
            music.display().lines[0],
            Machine::boot().text(0, " New track", '0', 'l')
        );
        assert_eq!(music.display().info, [0; 48]);
        assert!(!music.link.busy());
    }

    #[test]
    fn scrolling_leaves_time_for_the_clock() {
        let duration = Machine::boot().text(0, " 4:00", 's', 'l');
        let digits: Vec<_> = (0..60)
            .map(|s| Machine::boot().text(0, &format!(" 0:{s:02}"), 's', 'l'))
            .collect();
        for (lines, minimum, expected_changes) in [
            (["Night Train", "Artist"], 50, [1, 1]),
            (
                [
                    "The long and winding road to Helsinki",
                    "Åke Österman, The Midnight Orchestra",
                ],
                37,
                [5, 4],
            ),
        ] {
            let start = Instant::now();
            let source = feed(None);
            let mut music = Music::with_feed(source.clone());
            let mut last = Display::default();
            let mut changes = [0; 2];
            let mut shown = vec![];
            for frame in 0..3600 {
                let elapsed = frame as f64 / 60.;
                let now = start + Duration::from_secs_f64(elapsed);
                if frame % 30 == 0 {
                    source.lock().unwrap().latest = Some(Sample {
                        track: Track::new(
                            "test",
                            lines.map(String::from),
                            Some(elapsed),
                            Some(240.),
                            1.,
                        ),
                        at: now,
                    });
                }
                music.advance_at(if frame == 0 { 0. } else { 1. / 60. }, now);
                let display = music.display();
                if display.info != last.info {
                    assert_eq!(display.info[24..], duration[..24]);
                    let second = digits
                        .iter()
                        .position(|d| d[..24] == display.info[..24])
                        .unwrap();
                    // The LCD can change up to one frame after the predicted latch.
                    assert!(
                        (0.0..=1.02).contains(&(elapsed - second as f64)),
                        "{elapsed} {second}"
                    );
                    shown.push(second);
                }
                for (i, row) in display.lines.iter().enumerate() {
                    if row != &last.lines[i] {
                        changes[i] += 1;
                    }
                }
                last = display;
            }
            assert!(shown.len() >= minimum, "{shown:?}");
            assert!(shown.is_sorted_by(|a, b| a < b));
            assert_eq!(changes, expected_changes);
        }
    }

    #[test]
    fn single_digit_minutes_have_equal_margins_on_both_modules() {
        let mut sign = Machine::boot();
        sign.send(time_packet([Some(5), Some(240)]));
        for panel in sign.display().info.chunks(24) {
            assert_eq!(panel.iter().position(|&column| column != 0), Some(4));
            assert_eq!(panel.iter().rposition(|&column| column != 0), Some(19));
        }
    }

    #[test]
    fn both_modules_fit_single_double_and_triple_digit_minutes() {
        let mut sign = Machine::boot();
        for (times, font, top, bottom) in [
            ([Some(5), Some(240)], 's', " 0:05", " 4:00"),
            ([Some(599), Some(754)], 'n', "  9:59", " 12:34"),
            ([Some(600), Some(5999)], 'n', " 10:00", " 99:59"),
            ([Some(600), Some(6000)], 'n', " 10:00", "100:00"),
            ([Some(6000), Some(59999)], 'n', "100:00", "999:59"),
            ([Some(6000), None], 'n', "100:00", ""),
            ([Some(600), None], 'n', " 10:00", ""),
            ([None, Some(240)], 's', "", " 4:00"),
        ] {
            sign.send(time_packet(times));
            for (panel, text) in sign.display().info.chunks(24).zip([top, bottom]) {
                assert_eq!(
                    panel,
                    &Machine::boot().text(0, text, font, 'l')[..24],
                    "{times:?}"
                );
            }
        }
    }

    #[test]
    fn text_modes_and_waiting_for_the_modem_keep_now_playing_available() {
        use crate::service::{Custom, Mode, Platform, Schedule, Source};

        let music = Music::with_feed(feed(None));
        let mut platform = Platform::new(Schedule::default());
        platform.source = Source::NowPlaying(Box::new(music));
        platform.start_scroll(&Custom::default());
        platform.advance(2.);
        platform.modem_text(&Custom::default());
        platform.advance(5.);
        platform.mode = Mode::Service;
        assert!(matches!(platform.source, Source::NowPlaying(_)));
        assert_eq!(platform.frame(), crate::machine::Display::default());
        platform.wait_for_modem();
        platform.advance(185.);
        assert_eq!(platform.frame(), Machine::boot().departure(1, 0, 0));
        platform.mode = Mode::Service;
        assert!(matches!(platform.source, Source::NowPlaying(_)));
        assert_eq!(platform.frame(), crate::machine::Display::default());
    }

    #[test]
    fn stays_blank_across_long_gaps_until_playback_starts() {
        let source = feed(None);
        let mut music = Music::with_feed(source.clone());
        for dt in [165., 3600., 86_400.] {
            music.advance(dt);
            assert_eq!(music.display(), Display::default());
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
        assert_ne!(music.display().info, [0; 48]);
    }

    #[test]
    fn pause_and_seek_during_a_write_use_the_latest_position_next() {
        let source = feed(None);
        let mut music = Music::with_feed(source.clone());
        let start = Instant::now();
        let update = |ms, position, rate| {
            source.lock().unwrap().latest = Some(Sample {
                track: Track::new("test", Default::default(), Some(position), None, rate),
                at: start + Duration::from_millis(ms),
            });
        };
        update(0, 15.4, 1.);
        music.advance_at(0., start);
        assert_eq!(music.times[0], Some(16));
        update(100, 15.5, 0.);
        music.advance_at(0.1, start + Duration::from_millis(100));
        assert_eq!(music.display().info, [0; 48]);
        music.advance_at(0.9, start + Duration::from_secs(1));
        assert_eq!(music.times[0], Some(15));
        music.advance_at(1., start + Duration::from_secs(2));
        let paused = Machine::boot().text(0, " 0:15", 's', 'l');
        assert_eq!(music.display().info[..24], paused[..24]);
        assert_eq!(music.display().info[24..], [0; 24]);
        assert!(!music.link.busy());

        update(2000, 95., 0.);
        music.advance_at(0., start + Duration::from_secs(2));
        update(2200, 45., 0.);
        update(2300, 0., 0.);
        music.advance_at(1., start + Duration::from_secs(3));
        music.advance_at(1., start + Duration::from_secs(4));
        assert_eq!(
            music.display().info[..24],
            Machine::boot().text(0, " 0:00", 's', 'l')[..24]
        );
        assert!(!music.link.busy());
    }

    #[test]
    fn text_keeps_modem_timing_and_both_panels_clear_on_stop() {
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
        assert_eq!(music.display(), Display::default());
        music.advance(0.5);
        assert_eq!(music.display().lines, [[0; 96]; 2]);
        music.advance(1.5);
        assert_eq!(music.display().lines, [title, [0; 96]]);
        music.advance(2.);
        assert_eq!(music.display().lines, [title, artists]);
        music.advance(1.17);
        assert_eq!(music.display().info, [0; 48]);
        music.advance(0.02);
        assert_eq!(music.display().info[..24], elapsed[..24]);
        assert_eq!(music.display().info[24..], length[..24]);

        let frame = music.display();
        for dt in [165., 190., 86_400.] {
            music.advance(dt);
            assert_eq!(music.display(), frame);
            assert!(!music.link.busy());
        }
        update(paused(Some(191.)));
        music.advance(0.);
        music.advance(1.2);
        assert_eq!(
            music.display().info[..24],
            rom.text(0, "  3:11", 'n', 'l')[..24]
        );
        assert!(!music.link.busy());
        update(paused(None));
        music.advance(0.);
        music.advance(1.2);
        assert_eq!(music.display().info[..24], [0; 24]);
        assert_eq!(music.display().info[24..], length[..24]);
        update(Track::default());
        music.advance(0.);
        assert!(music.link.busy());
        // The gap starts while the clear command is still in flight.
        music.advance(3600.);
        assert_eq!(music.display(), Display::default());
        assert!(!music.link.busy());
    }
}
