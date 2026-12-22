//! sooda's Assembly 2013 demo drives the LCDs from a Teensy++ 2.0.
use crate::machine::Display;
use avr8rs::sim::cpu::{Bus, Cpu, avr_interrupt, execute};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read};
#[cfg(not(target_arch = "wasm32"))]
use std::{
    fs::File,
    path::{Path, PathBuf},
};

#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::Player;
#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::Player;

#[cfg(not(target_arch = "wasm32"))]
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
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(path: &Path) -> Result<Self, String> {
        File::open(path)
            .map_err(Into::into)
            .and_then(Self::read)
            .map_err(|error| format!("Could not load {} ({error})", path.display()))
    }

    pub fn read(reader: impl Read) -> Result<Self, Box<dyn std::error::Error>> {
        const MAX_BYTES: u64 = 256 * 1024;
        const EXPECTED: [u8; 32] = [
            0xcb, 0x5a, 0x6f, 0x80, 0xc6, 0xd4, 0x7c, 0xaf, 0x05, 0xf3, 0x2f, 0xd2, 0xed, 0x2b,
            0xea, 0x72, 0xfd, 0xcd, 0xb2, 0x4f, 0x98, 0x40, 0xff, 0xc5, 0x57, 0x7d, 0x3f, 0x68,
            0x90, 0x66, 0x1b, 0xf2,
        ];
        let mut bytes = Vec::new();
        reader.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("File is larger than the original release".into());
        }
        if bytes.starts_with(b"PK\x03\x04") {
            let mut archive = zip::ZipArchive::new(Cursor::new(std::mem::take(&mut bytes)))?;
            archive
                .by_name("demo.hex")?
                .take(MAX_BYTES)
                .read_to_end(&mut bytes)?;
        }
        if bytes.starts_with(b":") {
            bytes = decode_hex(std::str::from_utf8(&bytes)?)?;
        }
        if Sha256::digest(&bytes).as_slice() != EXPECTED {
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

#[cfg(all(test, not(target_arch = "wasm32")))]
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
