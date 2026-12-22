use crate::{
    hsl,
    live::Layout,
    machine::Packet,
    service::{Clock, Content, Custom, Mode, Platform, Service},
    speech::{PHRASES, Phrase, gsp::Input},
};
use std::io::BufRead;
use std::sync::mpsc::{self, Receiver};

pub const HELP: &str = r#"Laiturinäyttö • Helsinki metro

  laiturinaytto [--fullscreen] [--controls] [--width PIXELS] [--stdin]
                [--show "11 2:30 6"] [--text "Top|Bottom"] [--clock HH:MM]
                [--say RL] [--image FILE.png]
  laiturinaytto [--packet BODY] [--read] [--side front|rear] [--stdin]
  laiturinaytto --modem-scroll TEXT      Original controller · 24-column steps
  laiturinaytto --modem-scroll-fine TEXT Original controller · 6-column steps
  laiturinaytto --scroll "Top|Bottom"    Modified controller · 12 columns/s
  laiturinaytto --modem-image FILE.png   Approximate a picture with T writes
  laiturinaytto --encode-image FILE.png  Print the three packet commands to stdout
  laiturinaytto --diagnostics    Run the controller's switch test
  laiturinaytto --gsp INPUT      Run a speech firmware command or boot program
  laiturinaytto --probe          Trace stdin in simulated time, without a window
  laiturinaytto --live [STOP]     HSL metro · bilingual
  laiturinaytto --live-two [STOP] HSL metro · next two departures
    STOP is "Station 1" or "Station 2", an HSL stop code, or a stop ID.
    Default is "Kontula 2" (H0044, 1473602).
  laiturinaytto --now-playing [PLAYER]  Track details on macOS and Linux
  laiturinaytto --mpris [PLAYER] Linux alias for --now-playing
  laiturinaytto --demo [FILE]    Play sooda's demo from a local ZIP, HEX, or BIN
  laiturinaytto --export-audio DIRECTORY

Click the face or press F1 for controls. Drag to move. Esc hides the controls.
Space pauses departures, smooth scroll, or a demo. N advances, A announces, B blanks, F11 toggles fullscreen.

--stdin accepts one command per line
  live [STOP], live-two [STOP]     HSL bilingual or next two departures
  loop                             Manual departure loop
  now-playing [PLAYER]             macOS bundle ID or Linux MPRIS name, omit for automatic
  mpris [PLAYER]                   Linux alias for now-playing
  show NUMBER [MIN:SEC [TRAIN]]    EEPROM message, optional duration and symbol 0–6
  text Top|Bottom                  Send two rows through the 600-baud modem
  scroll Top|Bottom                Smooth scroll at 12 columns/s without the modem
  image FILE.png                   Direct LCD image, 120 × 16 black on white
  modem-image FILE.png             Fit ROM glyphs and send through the modem
  modem-scroll TEXT                Shift the upper row in 24-column steps at 600 baud
  modem-scroll-fine TEXT           Shift one mixed-case letter at a time (6 columns)
  packet BODY                      Write T, E, N, D, S, or L to the 8085
  read                             Read the selected modem response to stdout
  side front|rear                  View one output of the controller
  diagnostics                      Address, font, segments, and watchdog test
  gsp BYTES                        Speech serial input, e.g. @E+.@A-.A or esc
  gsp cycle, gsp select 1–6        Run either standalone speech boot program
  frame BITS                       Write 5520 unpadded bits directly to the LCDs
  clock system|HH:MM               Local time or a fixed dial
  say RL|KP|IK|MM|VS|S1            Play a recording
  demo [FILE]                      Play or restart next train takes no passengers
  stop, pause, resume, next, blank, test, boot, quit

--probe accepts packet, read, modem-scroll and modem-scroll-fine (one pass),
modem-image, diagnostics, gsp, wait SECONDS, bits front|rear, and quit.
Use boot or boot no-speech in --probe to trace a fresh controller startup.
Command-line sessions do not overwrite saved controls."#;

pub enum Command {
    Live(Layout, hsl::Platform),
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    NowPlaying(Option<String>),
    Loop,
    Demo(Option<std::path::PathBuf>),
    Show(u8, Option<(u8, u8)>, Option<u8>),
    Text(Custom),
    Scroll(Custom),
    Packet(Packet),
    Marquee(Vec<Packet>),
    Rear(bool),
    Gsp(Input),
    Frame(Box<crate::machine::Display>),
    Image {
        path: std::path::PathBuf,
        modem: bool,
    },
    Clock(Clock),
    Say(Phrase),
    Stop,
    Pause(bool),
    Next,
    Mode(Mode),
    Quit,
}

fn time(input: &str, max: u8) -> Result<(u8, u8), String> {
    let bad = || format!("Invalid time {input:?}");
    let (a, b) = input.split_once(':').ok_or_else(bad)?;
    let a = a.parse::<u8>().map_err(|_| bad())?;
    let b = b.parse::<u8>().map_err(|_| bad())?;
    if a > max || b > 59 {
        return Err(bad());
    }
    Ok((a, b))
}

pub fn rear(side: &str) -> Result<bool, String> {
    match side {
        "front" => Ok(false),
        "rear" => Ok(true),
        _ => Err("Expected front or rear".into()),
    }
}

pub fn print_reply(reply: Result<Vec<u8>, &'static str>) {
    match reply {
        Ok(body) => println!("reply {}", body.escape_ascii()),
        Err(error) => eprintln!("{error}"),
    }
}

fn speech_input(value: &str) -> Result<Input, String> {
    match value.split_once(' ').unwrap_or((value, "")) {
        ("select", number) => match number.parse::<u8>() {
            Ok(n @ 1..=6) => Ok(Input::Parallel(n)),
            _ => Err("Select speech input 1 through 6".into()),
        },
        ("cycle", "") => Ok(Input::Cycle),
        ("esc", "") => Ok(Input::Serial(vec![0x1b])),
        _ if !value.is_empty() && value.len() <= 128 && value.is_ascii() => {
            Ok(Input::Serial(value.as_bytes().to_vec()))
        }
        _ => Err("Supply 1 to 128 ASCII bytes for the speech unit".into()),
    }
}

pub fn parse(input: &str) -> Result<Command, String> {
    let (verb, value) = input.split_once(' ').unwrap_or((input, ""));
    let bad = || format!("Invalid command {input:?}. See --help.");
    Ok(match verb {
        "live" | "live-two" => {
            let layout = if verb == "live" {
                Layout::Bilingual
            } else {
                Layout::TwoDepartures
            };
            let value = value.trim();
            let platform = if value.is_empty() {
                hsl::DEFAULT
            } else {
                value.parse()?
            };
            Command::Live(layout, platform)
        }
        "mpris" if !cfg!(target_os = "linux") => return Err("MPRIS requires Linux".into()),
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        "now-playing" | "mpris" => Command::NowPlaying(if value.is_empty() {
            None
        } else {
            Some(crate::music::player_name(value).ok_or_else(bad)?.into())
        }),
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        "now-playing" => return Err("Now playing requires macOS or Linux".into()),
        "loop" if value.is_empty() => Command::Loop,
        "demo" => Command::Demo((!value.is_empty()).then(|| value.into())),
        "show" => {
            let mut args = value.split_whitespace();
            let n = args.next().ok_or_else(bad)?.parse().map_err(|_| bad())?;
            if !matches!(n,1|3..=8|11..=26) {
                return Err(format!("Unknown EEPROM record {n:02}"));
            }
            let duration = args.next().map(|t| time(t, 99)).transpose()?;
            let train = args
                .next()
                .map(|s| s.parse::<u8>())
                .transpose()
                .map_err(|_| bad())?;
            if args.next().is_some() || train.is_some_and(|t| t > 6) || duration == Some((0, 0)) {
                return Err(bad());
            }
            Command::Show(n, duration, train)
        }
        "text" | "scroll" => {
            let (top, bottom) = value.split_once('|').unwrap_or((value, ""));
            let limit = if verb == "scroll" {
                512
            } else {
                Packet::TEXT_LIMIT
            };
            if top.chars().count() > limit || bottom.chars().count() > limit {
                return Err(format!("Maximum {limit} characters per row for {verb}"));
            }
            let text = Custom {
                lines: [top.into(), bottom.into()],
                ..Default::default()
            };
            if verb == "scroll" {
                Command::Scroll(text)
            } else {
                Command::Text(text)
            }
        }
        "modem-scroll" | "modem-scroll-fine" => {
            let fine = verb == "modem-scroll-fine";
            Packet::check_marquee(value, fine)?;
            Command::Marquee(Packet::marquee(value, fine))
        }
        "packet" => Command::Packet(Packet::parse(value)?),
        "read" if value.is_empty() => Command::Packet(Packet::Read),
        "side" => Command::Rear(rear(value)?),
        "diagnostics" if value.is_empty() => Command::Mode(Mode::Diagnostics(0.)),
        "gsp" => Command::Gsp(speech_input(value)?),
        "frame" => Command::Frame(Box::new(crate::machine::Display::from_bits(value)?)),
        "image" | "modem-image" if !value.is_empty() => Command::Image {
            path: value.into(),
            modem: verb == "modem-image",
        },
        "clock" if value == "system" => Command::Clock(Clock::System),
        "clock" => {
            let (h, m) = time(value, 23)?;
            Command::Clock(Clock::Manual {
                seconds: f64::from(h) * 3600. + f64::from(m) * 60.,
                speed: 0.,
            })
        }
        "say" => Command::Say(
            PHRASES
                .into_iter()
                .find(|p| p.code.eq_ignore_ascii_case(value.trim_end_matches('.')))
                .ok_or_else(bad)?,
        ),
        "stop" => Command::Stop,
        "pause" | "resume" => Command::Pause(verb == "pause"),
        "next" => Command::Next,
        "blank" => Command::Mode(Mode::Blank),
        "test" => Command::Mode(Mode::All),
        "boot" => Command::Mode(Mode::Boot(0.)),
        "quit" => Command::Quit,
        _ => return Err(bad()),
    })
}

impl Platform {
    pub fn select(&mut self, number: u8, duration: Option<(u8, u8)>, train: Option<u8>) {
        let i = self
            .bank
            .iter()
            .rposition(|msg| msg.number == number)
            .unwrap();
        let (minutes, seconds) = duration.unwrap_or((2, 30));
        self.schedule.list = vec![Service {
            content: Content::Stored(i),
            minutes,
            seconds,
            train: train.unwrap_or(if number < 10 && number != 1 { 0 } else { 6 }),
            show_time: duration.is_some() || number >= 11 || number == 1,
            ..Default::default()
        }];
        self.schedule.current = 0;
        self.restart();
    }
}

pub fn stdin(ctx: eframe::egui::Context) -> Receiver<Command> {
    let (tx, rx) = mpsc::sync_channel(32);
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            match parse(&line) {
                Ok(command) => {
                    if tx.send(command).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
                Err(error) => eprintln!("{error}"),
            }
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controller_and_speech_commands() {
        assert!(matches!(parse("read"), Ok(Command::Packet(Packet::Read))));
        assert!(matches!(parse("side rear"), Ok(Command::Rear(true))));
        assert!(matches!(parse("side front"), Ok(Command::Rear(false))));
        assert!(matches!(
            parse("diagnostics"),
            Ok(Command::Mode(Mode::Diagnostics(0.)))
        ));
        assert!(matches!(parse("gsp cycle"), Ok(Command::Gsp(Input::Cycle))));
        assert!(matches!(
            parse("gsp select 4"),
            Ok(Command::Gsp(Input::Parallel(4)))
        ));
        assert!(matches!(parse("gsp esc"), Ok(Command::Gsp(Input::Serial(b))) if b == [27]));
        assert!(
            matches!(parse("gsp RL KP."), Ok(Command::Gsp(Input::Serial(b))) if b == b"RL KP.")
        );
        assert!(
            matches!(parse("modem-image two words.png"), Ok(Command::Image { modem: true, path }) if path == std::path::Path::new("two words.png"))
        );
        for body in [
            "0200400S00",
            "0200400L",
            "3300400N00",
            "12000nlTF\x19,\t\x7f",
            "0200400EAB06HIOK0000",
        ] {
            assert!(
                matches!(parse(&format!("packet {body}")), Ok(Command::Packet(Packet::Write(bytes))) if bytes == body.as_bytes())
            );
        }
        for bad in [
            "gsp",
            "gsp select",
            "gsp select 0",
            "gsp select 7",
            "gsp Å",
            "side both",
            "read 00",
            "diagnostics 1",
            "modem-image",
            "modem-scroll",
            "modem-scroll /–",
            "modem-scroll a\tb",
            "modem-scroll-fine a\x1ab",
            "packet 0200400S01",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn now_playing_commands() {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        assert!(matches!(
            parse("now-playing"),
            Ok(Command::NowPlaying(None))
        ));
        #[cfg(target_os = "linux")]
        {
            assert!(matches!(parse("mpris"), Ok(Command::NowPlaying(None))));
            for cmd in [
                "now-playing vlc.instance42",
                "mpris vlc.instance42",
                "mpris org.mpris.MediaPlayer2.vlc.instance42",
            ] {
                assert!(
                    matches!(parse(cmd), Ok(Command::NowPlaying(Some(name))) if name == "vlc.instance42")
                );
            }
        }
        #[cfg(target_os = "macos")]
        {
            assert!(
                matches!(parse("now-playing com.apple.Music"), Ok(Command::NowPlaying(Some(name))) if name == "com.apple.Music")
            );
            assert!(parse("mpris").is_err());
        }
        assert!(parse("now-playing two players").is_err());
        assert!(parse("mpris two players").is_err());
    }

    #[test]
    fn metro_platform_selection() {
        assert!(matches!(
            parse("live"),
            Ok(Command::Live(Layout::Bilingual, hsl::DEFAULT))
        ));
        assert!(matches!(
            parse("live-two"),
            Ok(Command::Live(Layout::TwoDepartures, hsl::DEFAULT))
        ));
        assert!(matches!(
            parse("live   "),
            Ok(Command::Live(Layout::Bilingual, hsl::DEFAULT))
        ));
        assert!(matches!(
            parse("live   Helsingin yliopisto 1  "),
            Ok(Command::Live(Layout::Bilingual, p)) if p.code == "H0021"
        ));
        assert!(matches!(
            parse("live-two  E0021 "),
            Ok(Command::Live(Layout::TwoDepartures, p)) if p.station == "Kivenlahti"
        ));
        for bad in [
            "live Kontula",
            "live Kontula 3",
            "live-two Vuosaari 1",
            "live 1234567",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn command_validation() {
        assert!(matches!(parse("loop"), Ok(Command::Loop)));
        assert!(matches!(parse("demo"), Ok(Command::Demo(None))));
        assert!(
            matches!(parse("demo a path/demo.hex"), Ok(Command::Demo(Some(path))) if path == std::path::Path::new("a path/demo.hex"))
        );
        assert!(matches!(
            parse("show 26 1:15 5"),
            Ok(Command::Show(26, Some((1, 15)), Some(5)))
        ));
        assert!(matches!(
            parse("say IK."),
            Ok(Command::Say(Phrase { message: 20, .. }))
        ));
        for cmd in [
            "show 27",
            "show 09",
            "show 1 4:60",
            "clock 24:00",
            "show 11 2:00 7",
            "say AA",
            "packet 0200400E02092323MM30",
            "packet 12000nlTå",
            "packet 0000400D",
        ] {
            assert!(parse(cmd).is_err());
        }
    }
}
