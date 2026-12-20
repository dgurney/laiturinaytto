//! sooda's Assembly 2013 demo drives the LCDs from a Teensy++ 2.0.
use crate::machine::Display;
use avr8rs::sim::cpu::{Bus, Cpu, avr_interrupt, execute};
use miniaudio::{Device, DeviceConfig, DeviceType, Format};
use ring::digest::{SHA256, digest};
use std::{
    fs::File,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};

pub fn default_path() -> Option<PathBuf> {
    Some(
        dirs::data_local_dir()?
            .join(env!("CARGO_PKG_NAME"))
            .join("next_train_takes_no_passengers.bin"),
    )
}

// The emulated board and playback timing are specific to this firmware.
pub struct Firmware(Vec<u8>);

impl Firmware {
    pub fn load(path: &Path) -> Result<Self, String> {
        Self::read(path).map_err(|error| format!("Could not load {} ({error})", path.display()))
    }

    fn read(path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        const MAX_BYTES: u64 = 256 * 1024;
        const EXPECTED: [u8; 32] = [
            0xcb, 0x5a, 0x6f, 0x80, 0xc6, 0xd4, 0x7c, 0xaf, 0x05, 0xf3, 0x2f, 0xd2, 0xed, 0x2b,
            0xea, 0x72, 0xfd, 0xcd, 0xb2, 0x4f, 0x98, 0x40, 0xff, 0xc5, 0x57, 0x7d, 0x3f, 0x68,
            0x90, 0x66, 0x1b, 0xf2,
        ];
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("File is larger than the original release".into());
        }
        if bytes.starts_with(b"PK\x03\x04") {
            let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
            bytes = Vec::new();
            archive
                .by_name("demo.hex")?
                .take(MAX_BYTES)
                .read_to_end(&mut bytes)?;
        }
        if bytes.starts_with(b":") {
            bytes = decode_hex(std::str::from_utf8(&bytes)?)?;
        }
        if digest(&SHA256, &bytes).as_ref() != EXPECTED {
            return Err("Expected sooda’s original Assembly 2013 demo".into());
        }
        Ok(Self(bytes))
    }
}

// The release contains contiguous data with a segment change at 64 KiB.
fn decode_hex(text: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    use ihex::Record;
    let mut flash = Vec::new();
    let mut base = 0;
    for record in ihex::Reader::new(text) {
        match record? {
            Record::Data { offset, value } if base + usize::from(offset) == flash.len() => {
                flash.extend(value)
            }
            Record::ExtendedSegmentAddress(segment) => base = usize::from(segment) << 4,
            Record::EndOfFile => return Ok(flash),
            _ => return Err("Unexpected record in demo.hex".into()),
        }
    }
    Err("Incomplete demo.hex".into())
}

const PORTD: usize = 0x2b;
const OCR0A: usize = 0x47;
const SPSR: usize = 0x4d;
const SPDR: usize = 0x4e;
const OCR2A: usize = 0xb3;
const TIMER2_COMPA: i64 = 13 * 2;
const RATE: usize = 16_000_000 / 256;
const SAMPLES: usize = RATE / 50;
// Hold the final screen for a second after the last credit scrolls off.
pub const DURATION: usize = 178;
const FRAMES: usize = DURATION * RATE / SAMPLES;

#[derive(Default)]
struct Ports {
    spi_ready: i64,
    upper: Vec<u8>,
    lower: Vec<u8>,
    display: Display,
}

impl Bus for Ports {
    fn read_data(&mut self, cpu: &mut Cpu, addr: usize) -> u8 {
        let value = cpu.read_data(addr);
        if addr == SPSR && self.spi_ready != 0 && cpu.cycles >= self.spi_ready {
            return value | 0x80;
        }
        value
    }

    fn write_data(&mut self, cpu: &mut Cpu, addr: usize, value: i64, mask: i64) {
        cpu.write_data(addr, value, mask);
        let value = value as u8;
        match addr {
            SPDR => {
                // LSB first, SPI clock = F_CPU / 32. PD7 steers the two shift clocks.
                self.spi_ready = cpu.cycles + 8 * 32;
                let wire = if cpu.data[PORTD] & 0x80 != 0 {
                    &mut self.upper
                } else {
                    &mut self.lower
                };
                wire.extend((0..8).map(|i| (value >> i) & 1));
            }
            PORTD if value & 0x40 != 0 && value & 0x0e != 0 => {
                let row = (value >> 1) & 7;
                self.display.latch(row, &self.upper, &self.lower);
                self.upper.clear();
                self.lower.clear();
            }
            _ => {}
        }
    }
}

struct Frame {
    samples: [u8; SAMPLES],
    display: Display,
}

struct Teensy {
    cpu: Cpu,
    io: Ports,
    timer: i64,
    pwm: i64,
}

impl Teensy {
    fn new(firmware: Firmware) -> Self {
        let mut board = Self {
            cpu: Cpu::new(firmware.0, 8192),
            io: Ports::default(),
            timer: 0,
            pwm: 0,
        };
        // The last sequencer entry references unused SRAM. A zero-filled
        // buffer there would start an unintended 32-second sample.
        board.cpu.data[0x100..].fill(0xff);
        // Run through the five-second power-on delay before starting playback.
        while !board.cpu.interrupts_enabled() {
            board.step();
        }
        board.timer = board.cpu.cycles;
        board.pwm = board.timer;
        board
    }

    fn step(&mut self) {
        let opcode = self.cpu.prog_word(self.cpu.pc);
        execute(&mut self.cpu, &mut self.io, i64::from(opcode));
    }

    fn sample(&mut self) -> u8 {
        self.pwm += 256;
        while self.cpu.cycles < self.pwm {
            // Timer 2 in CTC mode clocks the music sequencer. It changes its
            // own compare value to vary the pitch.
            let compare = self.timer + (i64::from(self.cpu.data[OCR2A]) + 1) * 32;
            if self.cpu.cycles >= compare {
                self.timer = compare;
                if self.cpu.interrupts_enabled() {
                    avr_interrupt(&mut self.cpu, TIMER2_COMPA);
                    self.cpu.cycles += 2; // Four cycles for interrupt entry, two in avr8rs.
                }
            }
            self.step();
        }
        self.cpu.data[OCR0A]
    }

    fn frame(&mut self) -> Frame {
        Frame {
            samples: std::array::from_fn(|_| self.sample()),
            display: self.io.display.clone(),
        }
    }
}

// One writer runs the AVR ahead of playback. The audio callback never waits
// on the emulator, and the UI reads the LCDs at the same sample position.
struct Timeline {
    frames: Box<[OnceLock<Frame>]>,
    position: AtomicUsize,
    paused: AtomicBool,
}

impl Timeline {
    fn new(firmware: Firmware) -> Arc<Self> {
        let timeline = Arc::new(Self {
            frames: (0..FRAMES).map(|_| OnceLock::new()).collect(),
            position: AtomicUsize::new(0),
            paused: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&timeline);
        std::thread::spawn(move || {
            let mut board = Teensy::new(firmware);
            for index in 0..FRAMES {
                let Some(timeline) = weak.upgrade() else {
                    break;
                };
                timeline.frames[index].get_or_init(|| board.frame());
            }
        });
        timeline
    }

    fn advance(&self, count: usize, mut output: impl FnMut(&[u8])) {
        if self.paused.load(Relaxed) {
            return;
        }
        let start = self.position.load(Relaxed);
        let mut at = start;
        let end = (at + count).min(self.frames.len() * SAMPLES);
        while at < end {
            let Some(frame) = self.frames[at / SAMPLES].get() else {
                break;
            };
            let offset = at % SAMPLES;
            let n = (SAMPLES - offset).min(end - at);
            output(&frame.samples[offset..offset + n]);
            at += n;
        }
        // A seek from the UI takes precedence over this callback.
        let _ = self.position.compare_exchange(start, at, Relaxed, Relaxed);
    }

    fn fill_audio(&self, buffer: &mut [i16]) {
        let mut offset = 0;
        self.advance(buffer.len(), |samples| {
            for &sample in samples {
                buffer[offset] = (i16::from(sample) - 128) << 8;
                offset += 1;
            }
        });
        buffer[offset..].fill(0);
    }

    fn audio(self: &Arc<Self>, volume: f32) -> Result<Device, miniaudio::Error> {
        let mut cfg = DeviceConfig::new(DeviceType::Playback);
        cfg.playback_mut().set_format(Format::S16);
        cfg.playback_mut().set_channels(1);
        cfg.set_sample_rate(RATE as u32);
        let mut device = Device::new(None, &cfg)?;
        let timeline = self.clone();
        device.set_data_callback(move |_, output, _| {
            timeline.fill_audio(output.as_samples_mut::<i16>());
        });
        device.set_master_volume(volume)?;
        device.start()?;
        Ok(device)
    }
}

pub struct Player {
    timeline: Arc<Timeline>,
    pub audio: Result<Device, miniaudio::Error>,
}

impl Player {
    pub fn new(firmware: Firmware, volume: f32) -> Self {
        let timeline = Timeline::new(firmware);
        let audio = timeline.audio(volume);
        if let Err(error) = audio {
            eprintln!("Playing demo without audio ({error:?})");
        }
        Self { timeline, audio }
    }

    pub fn paused(&self) -> bool {
        self.timeline.paused.load(Relaxed)
    }

    pub fn pause(&self, paused: bool) {
        self.timeline.paused.store(paused, Relaxed);
    }

    pub fn restart(&self) {
        self.seek(0.);
        self.pause(false);
    }

    pub fn seconds(&self) -> f64 {
        self.timeline.position.load(Relaxed) as f64 / RATE as f64
    }

    pub fn seek(&self, seconds: f64) {
        let position = (seconds * RATE as f64) as usize;
        self.timeline
            .position
            .store(position.min(DURATION * RATE - 1), Relaxed);
    }

    pub fn display(&self) -> Option<&Display> {
        let i = self.timeline.position.load(Relaxed) / SAMPLES;
        Some(&self.timeline.frames.get(i)?.get()?.display)
    }

    pub fn advance(&self, dt: f64) {
        if self.audio.is_err() {
            self.timeline
                .advance((dt * RATE as f64).round() as usize, |_| {});
        }
    }

    pub fn finished(&self) -> bool {
        self.timeline.position.load(Relaxed) >= DURATION * RATE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo_board() -> Teensy {
        let path = std::env::var_os("LAITURINAYTTO_DEMO")
            .map(PathBuf::from)
            .or_else(default_path)
            .expect("Set LAITURINAYTTO_DEMO to the release ZIP, HEX, or BIN file");
        Teensy::new(Firmware::load(&path).unwrap())
    }

    #[test]
    fn reject_invalid_firmware_before_starting_the_avr() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("demo.bin");
        assert!(Firmware::load(&path).is_err());
        for data in [
            b"PK\x03\x04bad zip".as_slice(),
            b":00000001FF",
            b"unrelated binary",
        ] {
            std::fs::write(&path, data).unwrap();
            assert!(Firmware::load(&path).is_err());
        }
    }

    #[test]
    fn hex_requires_contiguous_records_and_an_end_marker() {
        let data = ":020000000102FB\n";
        assert_eq!(decode_hex(&format!("{data}:00000001FF")).unwrap(), [1, 2]);
        assert!(decode_hex(data).is_err());
        assert!(decode_hex(":020001000102FA\n:00000001FF").is_err());
    }

    #[test]
    #[ignore = "requires sooda’s demo firmware"]
    fn firmware_drives_the_lcd_and_soundtrack() {
        let mut board = demo_board();
        let mut frame = board.frame();
        for _ in 1..25 {
            frame = board.frame();
        }
        // "Hello assembly 2013" above a solid strip, then the strips swap.
        assert_eq!(frame.display.lines[1], [0x7fffff; 96]);
        assert_eq!(frame.display.info[24..], [0x7fffff; 24]);
        let greeting = frame.display.lines[0];
        assert_eq!(greeting.iter().map(|x| x.count_ones()).sum::<u32>(), 548);
        for _ in 25..50 {
            frame = board.frame();
        }
        assert_eq!(frame.display.lines[0], [0x7fffff; 96]);
        assert_eq!(frame.display.lines[1], greeting);
        assert!(frame.samples.iter().all(|&s| s == 127));
        for _ in 50..400 {
            frame = board.frame();
        }
        assert!(frame.samples.iter().any(|&s| s < 100));
        assert!(frame.samples.iter().any(|&s| s > 160));
    }

    #[test]
    fn audio_and_display_share_one_position_even_when_buffering() {
        let timeline = Arc::new(Timeline {
            frames: vec![OnceLock::new(), OnceLock::new(), OnceLock::new()].into_boxed_slice(),
            position: AtomicUsize::new(SAMPLES - 1),
            paused: AtomicBool::new(false),
        });
        let player = Player {
            timeline: timeline.clone(),
            audio: Err(miniaudio::Error::NoBackend),
        };
        for (index, sample) in [0, 255].into_iter().enumerate() {
            timeline.frames[index].get_or_init(|| Frame {
                samples: [sample; SAMPLES],
                display: Display::default(),
            });
        }
        let mut buffer = [1; SAMPLES + 2];
        timeline.fill_audio(&mut buffer);
        assert_eq!(buffer[0], i16::MIN);
        assert_eq!(buffer[1..=SAMPLES], [32512; SAMPLES]);
        assert_eq!(buffer[SAMPLES + 1], 0);
        assert_eq!(timeline.position.load(Relaxed), 2 * SAMPLES);
        assert!(player.display().is_none());
        player.pause(true);
        player.seek(0.);
        assert!(player.display().is_some());
        timeline.fill_audio(&mut buffer);
        assert_eq!(buffer, [0; SAMPLES + 2]);
        assert_eq!(player.seconds(), 0.);
        player.restart();
        player.advance(0.1);
        assert_eq!(player.seconds(), 0.04);
    }

    #[test]
    #[ignore = "requires sooda’s demo firmware and runs all 178 seconds"]
    fn demo_finishes_on_the_last_credit() {
        let mut board = demo_board();
        for _ in 1..FRAMES {
            board.frame();
        }
        let last = board.frame();
        assert_eq!(board.cpu.pc * 2, 0x1027c);
        assert_eq!(
            last.display.lines[0]
                .iter()
                .map(|x| x.count_ones())
                .sum::<u32>(),
            406
        );
        assert_eq!(last.display.lines[1], [0; 96]);
        assert_eq!(last.samples, [128; SAMPLES]);
    }
}
