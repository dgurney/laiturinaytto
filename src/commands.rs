use crate::{
    live::Layout,
    service::{Clock, Content, Custom, Mode, Platform, Service},
    speech::{PHRASES, Phrase},
};
use std::io::BufRead;
use std::sync::mpsc::{self, Receiver};

pub const HELP: &str = r#"Laiturinäyttö • Helsinki metro

  laiturinaytto [--fullscreen] [--controls] [--width PIXELS] [--stdin]
                [--show "11 2:30 6"] [--text "Top|Bottom"] [--clock HH:MM]
                [--scroll "Top|Bottom"] [--say RL] [--image FILE.png]
  laiturinaytto [--packet BODY] [--stdin]
  laiturinaytto --live           Kontula, platform 2 · HSL westbound service
  laiturinaytto --live-two       Kontula, platform 2 · next two departures
  laiturinaytto --mpris          Now playing from the Linux desktop
  laiturinaytto --demo [FILE]    Play sooda's demo from a local ZIP, HEX, or BIN
  laiturinaytto --export-audio DIRECTORY

Click the face or press F1 for controls. Drag to move. Esc hides the controls.
Space pauses departures, N advances, A announces, B blanks, F11 toggles fullscreen.

--stdin accepts one command per line
  live, live-two, loop             HSL bilingual, next two departures, or manual loop
  mpris                            Follow the active MPRIS player (Linux)
  show NUMBER [MIN:SEC [TRAIN]]    EEPROM message, optional duration and symbol 0–6
  text Top|Bottom                  Write two lines in the ROM font
  scroll Top|Bottom                Scroll arbitrary text
  image FILE.png                   Black pixels on a 120 × 16 white canvas
  packet BODY                      Send a T, E, N, or D command to the 8085
  frame BITS                       5520 unpadded LCD data bits
  clock system|HH:MM               Local time or a fixed dial
  say RL|KP|IK|MM|VS|S1            Play a recording
  demo [FILE]                      Play or restart next train takes no passengers
  stop, pause, resume, next, blank, test, boot, quit

Command-line sessions do not overwrite saved controls."#;

pub enum Command {
    Live(Layout),
    #[cfg(target_os = "linux")]
    Mpris,
    Loop,
    Demo(Option<std::path::PathBuf>),
    Show(u8, Option<(u8, u8)>, Option<u8>),
    Text(Custom),
    Packet(crate::machine::Packet),
    Frame(Box<crate::machine::Display>),
    Image(std::path::PathBuf),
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

pub fn parse(input: &str) -> Result<Command, String> {
    let (verb, value) = input.split_once(' ').unwrap_or((input, ""));
    let bad = || format!("Invalid command {input:?}. See --help.");
    Ok(match verb {
        "live" if value.is_empty() => Command::Live(Layout::Bilingual),
        "live-two" if value.is_empty() => Command::Live(Layout::TwoDepartures),
        #[cfg(target_os = "linux")]
        "mpris" if value.is_empty() => Command::Mpris,
        #[cfg(not(target_os = "linux"))]
        "mpris" => return Err("MPRIS requires Linux".into()),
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
            let limit = if verb == "scroll" { 512 } else { 32 };
            if top.chars().count() > limit || bottom.chars().count() > limit {
                return Err(format!("Maximum {limit} characters per row for {verb}"));
            }
            Command::Text(Custom {
                lines: [top.into(), bottom.into()],
                scroll: verb == "scroll",
                ..Default::default()
            })
        }
        "packet" => Command::Packet(crate::machine::Packet::parse(value)?),
        "frame" => Command::Frame(Box::new(crate::machine::Display::from_bits(value)?)),
        "image" => Command::Image(value.into()),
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
    fn command_validation() {
        assert!(matches!(
            parse("live"),
            Ok(Command::Live(Layout::Bilingual))
        ));
        assert!(matches!(
            parse("live-two"),
            Ok(Command::Live(Layout::TwoDepartures))
        ));
        #[cfg(target_os = "linux")]
        assert!(matches!(parse("mpris"), Ok(Command::Mpris)));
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
            "mpris extra",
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
