//! Run controller experiments in simulated time, without a display or sound device.
#[cfg(any(test, not(target_arch = "wasm32")))]
use super::Packet;
use super::{CPU_HZ, Display, Machine};
use crate::speech::Recording;
#[cfg(not(target_arch = "wasm32"))]
use crate::{
    commands::{self, Command},
    service::Mode,
    speech::gsp::Gsp,
};
#[cfg(not(target_arch = "wasm32"))]
use std::io::{self, BufRead, Error, Write};
use std::sync::OnceLock;

#[cfg(any(test, not(target_arch = "wasm32")))]
pub(super) fn send(sign: &mut Machine, packet: Packet) {
    sign.transmit(packet);
    sign.run_pending(u64::MAX);
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Serial {
    ToStation,
    FromStation,
    ToSpeech,
    FromSpeech,
}

#[derive(Clone)]
#[cfg_attr(
    target_arch = "wasm32",
    expect(dead_code, reason = "Only the CLI prints the full controller trace")
)]
enum Event {
    Latch {
        rear: bool,
        row: u8,
        image: Box<Display>,
    },
    Note(&'static str),
    Audio(String, usize),
    Serial {
        direction: Serial,
        bytes: Vec<u8>,
    },
}

#[derive(Clone)]
pub(super) struct Trace {
    start: u64,
    last_byte: u64,
    events: Vec<(f64, Event)>,
}

impl Trace {
    fn new(start: u64) -> Self {
        Self {
            start,
            last_byte: start,
            events: Vec::new(),
        }
    }

    fn elapsed(&self, now: u64) -> f64 {
        (now - self.start) as f64 / CPU_HZ as f64
    }

    pub(super) fn note(&mut self, now: u64, message: &'static str) {
        self.events.push((self.elapsed(now), Event::Note(message)));
    }

    pub(super) fn latch(&mut self, now: u64, rear: bool, row: u8, image: &Display) {
        self.events.push((
            self.elapsed(now),
            Event::Latch {
                rear,
                row,
                image: Box::new(image.clone()),
            },
        ));
    }

    pub(super) fn audio(&mut self, now: u64, recording: &Recording) {
        self.events.push((
            self.elapsed(now),
            Event::Audio(recording.code.clone(), recording.pcm.len()),
        ));
    }

    pub(super) fn serial(&mut self, now: u64, direction: Serial, byte: u8) {
        let t = self.elapsed(now);
        let gap = now - self.last_byte;
        self.last_byte = now;
        if let Some((
            _,
            Event::Serial {
                direction: previous,
                bytes,
            },
        )) = self.events.last_mut()
            && *previous == direction
            && gap < CPU_HZ / 20
        {
            bytes.push(byte);
        } else {
            self.events.push((
                t,
                Event::Serial {
                    direction,
                    bytes: vec![byte],
                },
            ));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn write_to(&self, out: &mut impl Write) -> io::Result<()> {
        for (t, event) in &self.events {
            match event {
                Event::Note(text) => writeln!(out, "+{t:.6}  {text}")?,
                Event::Audio(code, samples) => {
                    writeln!(out, "+{t:.6}  audio {code}  {samples} samples")?
                }
                Event::Serial { direction, bytes } => {
                    let name = match direction {
                        Serial::ToStation => "8085 > modem ",
                        Serial::FromStation => "modem > 8085 ",
                        Serial::ToSpeech => "8085 > speech",
                        Serial::FromSpeech => "speech > 8085",
                    };
                    if matches!(direction, Serial::ToStation | Serial::FromStation) {
                        writeln!(out, "+{t:.6}  {name}  {bytes:02X?}")?;
                    } else {
                        writeln!(out, "+{t:.6}  {name}  {}", bytes.escape_ascii())?;
                    }
                }
                Event::Latch { rear, row, image } => {
                    let side = if *rear { "rear " } else { "front" };
                    let (name, data): (_, &[u32]) = match row {
                        1 => ("upper", &image.lines[0]),
                        2 => ("lower", &image.lines[1]),
                        4 => ("aux  ", &image.info),
                        _ => unreachable!(),
                    };
                    let lit: u32 = data.iter().map(|column| column.count_ones()).sum();
                    let strip: String = data
                        .iter()
                        .map(|column| match column.count_ones() {
                            0 => ' ',
                            1..=5 => '.',
                            6..=12 => '+',
                            13..=22 => '*',
                            _ => '#',
                        })
                        .collect();
                    writeln!(out, "+{t:.6}  {side} {name} {lit:4} |{strip}|")?;
                }
            }
        }
        Ok(())
    }
}

fn diagnostics() -> &'static Trace {
    static TEST: OnceLock<Trace> = OnceLock::new();
    TEST.get_or_init(|| {
        let mut sign = Machine::boot();
        sign.board.trace = Some(Trace::new(sign.board.cycles));
        sign.board.switches |= 0x80;
        // The last screen stays latched while the CPU waits for the watchdog.
        while sign.cpu.registers().pc != 0x0f1a {
            sign.step();
        }
        let mut trace = sign.board.trace.unwrap();
        trace.note(sign.board.cycles, "ROM waiting for watchdog reset");
        trace
    })
}

pub fn diagnostic_frame(time: f64, rear: bool) -> Display {
    for (at, event) in diagnostics().events.iter().rev() {
        if let Event::Latch {
            rear: side, image, ..
        } = event
            && rear == *side
            && *at <= time
        {
            return image.as_ref().clone();
        }
    }
    Display::default()
}

pub fn diagnostic_delay(time: f64) -> f64 {
    diagnostics()
        .events
        .iter()
        .find(|(at, _)| *at > time)
        .map_or(f64::INFINITY, |(at, _)| at - time)
}

#[cfg(not(target_arch = "wasm32"))]
fn trace(
    sign: &mut Machine,
    out: &mut impl Write,
    run: impl FnOnce(&mut Machine),
) -> io::Result<()> {
    sign.board.trace = Some(Trace::new(sign.board.cycles));
    run(sign);
    let trace = sign.board.trace.take().unwrap();
    trace.write_to(out)?;
    while let Some(reply) = sign.take_reply() {
        match reply {
            Ok(body) => writeln!(out, "reply {}", body.escape_ascii())?,
            Err(error) => writeln!(out, "error {error}")?,
        }
    }
    writeln!(out, "+{:.6}  done", trace.elapsed(sign.board.cycles))
}

#[cfg(not(target_arch = "wasm32"))]
fn writes(
    sign: &mut Machine,
    out: &mut impl Write,
    packets: impl IntoIterator<Item = Packet>,
) -> io::Result<()> {
    for packet in packets {
        if let Packet::Write(body) = &packet {
            writeln!(out, "packet {}", body.escape_ascii())?;
        }
        trace(sign, out, |sign| send(sign, packet))?;
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn run(input: impl BufRead, out: &mut impl Write) -> io::Result<()> {
    let mut sign = Machine::with_speech();
    let mut gsp = Gsp::default();
    for line in input.lines() {
        let line = line?;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if matches!(line.as_str(), "boot" | "boot no-speech") {
            sign = Machine::power_on(line == "boot", Some(Trace::new(0)));
            let boot = sign.board.trace.take().unwrap();
            boot.write_to(out)?;
            writeln!(out, "+{:.6}  done", boot.elapsed(sign.board.cycles))?;
        } else if let Some(value) = line.strip_prefix("wait ") {
            let time = value.parse::<f64>().map_err(Error::other)?;
            if !time.is_finite() || time < 0. {
                return Err(Error::other("Expected a non-negative duration in seconds"));
            }
            trace(&mut sign, out, |sign| {
                sign.advance(time);
            })?;
        } else if let Some(side) = line.strip_prefix("bits ") {
            let rear = commands::rear(side).map_err(Error::other)?;
            writeln!(out, "frame {}", sign.face(rear).bits())?;
        } else {
            match commands::parse(&line).map_err(Error::other)? {
                Command::Packet(packet) => trace(&mut sign, out, |sign| send(sign, packet))?,
                Command::Marquee(frames) => writes(&mut sign, out, frames)?,
                Command::Image { path, modem: true } => {
                    let frame = Display::from_png(&path, false).map_err(Error::other)?;
                    writes(&mut sign, out, frame.modem_packets())?;
                }
                Command::Gsp(input) => {
                    write!(out, "{}", gsp.execute(input).map_err(Error::other)?)?
                }
                Command::Mode(Mode::Diagnostics(_)) => diagnostics().write_to(out)?,
                Command::Quit => break,
                _ => return Err(Error::other(format!("Unsupported probe command {line:?}"))),
            }
        }
    }
    Ok(())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn session(input: &str) -> String {
        let mut output = Vec::new();
        run(input.as_bytes(), &mut output).unwrap();
        String::from_utf8(output).unwrap()
    }

    #[test]
    fn startup_detects_the_box_and_reports_its_status() {
        let trace = session("boot no-speech\npacket 0200400S\nread\nboot\npacket 0200400S\nread\n");
        let (unplugged, connected) = trace.split_once("reply 02004F0F0").unwrap();
        assert_eq!(unplugged.matches("8085 > speech  @E+.").count(), 3);
        assert!(!unplugged.contains("speech > 8085"));
        assert_eq!(connected.matches("8085 > speech  @E+.").count(), 1);
        assert!(connected.contains("speech > 8085  \\r"));
        assert!(connected.contains("reply 02004F0O"));
    }

    #[test]
    fn raw_script_round_trips_and_a_short_reply_does_not_end_the_session() {
        let output =
            session("packet 12000blTe\nread\npacket 33000nlTRear\nbits front\nbits rear\n");
        assert!(output.contains("error Incomplete or corrupt modem reply"));
        assert!(output.contains("modem > 8085   [30, 31, 05]"));
        assert!(output.contains("8085 > modem   [7F, 7F, 10, 31, 7F, 7F]"));
        let frames: Vec<_> = output
            .lines()
            .filter_map(|line| line.strip_prefix("frame "))
            .map(|bits| Display::from_bits(bits).unwrap())
            .collect();
        assert_eq!(frames.len(), 2);
        assert_ne!(frames[0].lines[0], [0; 96]);
        assert_eq!(frames[0].info, [0; 48]);
        assert_eq!(frames[1].lines, [[0; 96]; 2]);
        assert_ne!(frames[1].info, [0; 48]);
    }
}
