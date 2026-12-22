//! GSP-AS85. Run the HD63701 ROM between serial bytes and supply one IRQ1
//! per codec sample. The 8085 and host audio device keep their own clocks.
use super::{BANKS, PHRASES, Phrase, Recording, decode};
use mc6801_core::{Cpu, Memory, VEC_SCI};
use std::borrow::Cow;

pub(super) const MCU: &[u8; 4096] = include_bytes!("../../roms/gspbox/mcurom.bin");

#[derive(Clone, Default)]
pub struct Output {
    pub serial: Vec<u8>,
    pub samples: Vec<u8>,
    pub phrases: Vec<(Phrase, u8)>,
}

impl std::fmt::Display for Output {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if !self.serial.is_empty() {
            writeln!(out, "GSP  {}", self.serial.escape_ascii())?;
        }
        if !self.samples.is_empty() {
            write!(out, "audio")?;
            for (p, level) in &self.phrases {
                write!(out, " {}@{}", p.code, level)?;
            }
            writeln!(out, "  {} samples", self.samples.len())?;
        }
        Ok(())
    }
}

impl Output {
    pub fn recording(self) -> Option<Recording> {
        if self.samples.is_empty() {
            return None;
        }
        let code = self
            .phrases
            .iter()
            .map(|(p, _)| p.code)
            .collect::<Vec<_>>()
            .join(" ");
        Some(Recording {
            code,
            pcm: self.samples.into_iter().map(decode).collect(),
        })
    }
}

#[derive(Clone)]
struct Board {
    banks: [Cow<'static, [u8]>; 5],
    ram: [u8; 256],
    pins: u8,
    parallel: u8,
    output: Output,
}

impl Memory for Board {
    fn read(&mut self, addr: u16) -> u8 {
        if addr == 0x12 {
            self.ram[0x11] &= 0x3f; // Reading RDR clears RDRF and overrun.
        }
        self.peek(addr)
    }

    fn peek(&self, addr: u16) -> u8 {
        match addr {
            0x11 => self.ram[0x11] | 0x20, // TDRE
            0x15 => self.pins,
            0x20..=0x3f | 0x100..=0x7fff => {
                let port = self.ram[0x17];
                let offset = usize::from(addr) | (usize::from(port & 0x80) << 8);
                self.banks
                    .get(usize::from(port & 7))
                    .map_or(0xff, |bank| bank[offset])
            }
            0..=0xff => self.ram[usize::from(addr)],
            0xb000 => self.parallel,
            0xf000.. => MCU[usize::from(addr - 0xf000)],
            _ => 0xff,
        }
    }

    fn write(&mut self, addr: u16, value: u8) {
        match addr {
            0x13 => self.output.serial.push(value),
            0x11 => self.ram[0x11] = (value & 0x1f) | (self.ram[0x11] & 0xc0),
            0..=0xff => self.ram[usize::from(addr)] = value,
            0xa000 => self.output.samples.push(value),
            _ => {}
        }
    }
}

pub enum Input {
    Serial(Vec<u8>),
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "Only the CLI selects a parallel input")
    )]
    Parallel(u8),
    Cycle,
}

impl Input {
    pub fn serial(value: &str) -> Result<Self, String> {
        if value.is_empty() || value.len() > 128 || !value.is_ascii() {
            return Err("Supply 1 to 128 ASCII bytes for the speech unit".into());
        }
        Ok(Self::Serial(value.as_bytes().to_vec()))
    }
}

#[derive(Clone)]
pub struct Gsp {
    cpu: Cpu,
    board: Board,
}

impl Default for Gsp {
    fn default() -> Self {
        let mut unit = Self::power_on(0x22);
        unit.run_until(None).unwrap();
        unit
    }
}

impl Gsp {
    fn power_on(pins: u8) -> Self {
        let mut board = Board {
            banks: BANKS.map(|bank| Cow::Borrowed(bank.as_slice())),
            ram: [0; 256],
            pins,
            parallel: 0xff,
            output: Output::default(),
        };
        let mut cpu = Cpu::new();
        cpu.reset(&mut board);
        Self { cpu, board }
    }

    pub fn execute(&mut self, input: Input) -> Result<Output, &'static str> {
        // The two stand-alone programs are selected at reset, independently
        // of any serial session. Stop after the chosen clip or one full pass.
        let (pins, parallel, stop) = match input {
            Input::Serial(bytes) => return self.send(&bytes),
            Input::Parallel(number) => (0, !number, 0xf232),
            Input::Cycle => (2, 0xff, 0xf250),
        };
        let mut unit = Self::power_on(pins);
        unit.board.parallel = parallel;
        unit.run_until(Some(stop))?;
        Ok(unit.board.output)
    }

    pub fn in_directory(&self) -> bool {
        // The ROM sets bit 2 at FBA7 before the prompt and clears it at FB66 on Esc.
        self.board.ram[0x6a] & 0x04 != 0
    }

    pub fn send(&mut self, bytes: &[u8]) -> Result<Output, &'static str> {
        for &byte in bytes {
            self.receive(byte)?;
        }
        Ok(std::mem::take(&mut self.board.output))
    }

    /// The live receiver masks serial input at F890 as soon as playback starts.
    pub fn send_until_playback(&mut self, bytes: &[u8]) -> Result<(Output, usize), &'static str> {
        let mut received = 0;
        for &byte in bytes {
            self.receive(byte)?;
            received += 1;
            if !self.board.output.samples.is_empty() {
                break;
            }
        }
        Ok((std::mem::take(&mut self.board.output), received))
    }

    fn receive(&mut self, byte: u8) -> Result<(), &'static str> {
        self.board.ram[0x12] = byte;
        self.board.ram[0x11] |= 0x80;
        // A masked SCI event wakes SLP without stacking an interrupt.
        if self.board.ram[0x11] & 0x10 != 0 && !self.cpu.registers().cc.irq_inhibit() {
            self.interrupt(VEC_SCI);
        }
        if let Err(error) = self.run_until(None) {
            *self = Self::default();
            return Err(error);
        }
        Ok(())
    }

    fn interrupt(&mut self, vector: u16) {
        // The core supplies the IRQ stack frame but only has an IRQ1 pin.
        self.cpu.set_irq(true);
        self.cpu.step(&mut self.board);
        self.cpu.set_irq(false);
        if vector != mc6801_core::VEC_IRQ {
            self.cpu.registers_mut().pc = self.board.read_word(vector);
        }
    }

    fn run_until(&mut self, stop: Option<u16>) -> Result<(), &'static str> {
        // A full queue of 20 long phrases takes about 16 million instructions.
        for _ in 0..20_000_000 {
            if !self.step() || stop == Some(self.cpu.registers().pc) {
                return Ok(());
            }
            if self.cpu.illegal() {
                break;
            }
        }
        Err("Speech ROM did not finish the command. The speech unit was reset.")
    }

    fn step(&mut self) -> bool {
        let r = self.cpu.registers_mut();
        let pc = r.pc;
        if pc == 0xf8da && r.x == pc {
            self.interrupt(mc6801_core::VEC_IRQ);
            return true;
        }
        if pc == 0xf8b3 {
            // Trace the ROM's descriptor choice and the three attenuator bits.
            if let Some(phrase) = PHRASES
                .into_iter()
                .find(|p| matches!(usize::from(r.x).checked_sub(p.descriptor()), Some(0 | 4)))
            {
                let slot = usize::from(r.b - 0xd5) / 2;
                let level = 7 - (self.board.ram[0xc0 + slot] >> 3 & 7);
                self.board.output.phrases.push((phrase, level));
            }
        }
        // Hitachi extensions to the Motorola core.
        let op = self.board.peek(pc);
        match op {
            0x18 => {
                let d = r.d();
                r.set_d(r.x);
                r.x = d;
                r.pc += 1;
            }
            0x1a => {
                r.pc += 1;
                return false;
            }
            0x61 | 0x62 | 0x65 | 0x6b | 0x71 | 0x72 | 0x75 | 0x7b => {
                let mask = self.board.peek(pc + 1);
                let base = if op < 0x70 { r.x } else { 0 };
                let addr = base.wrapping_add(u16::from(self.board.peek(pc + 2)));
                let value = self.board.read(addr);
                let result = match op & 15 {
                    1 | 11 => value & mask, // AIM, TIM
                    2 => value | mask,      // OIM
                    5 => value ^ mask,      // EIM
                    _ => unreachable!(),
                };
                if op & 15 != 11 {
                    self.board.write(addr, result);
                }
                r.cc.set_nz8(result);
                r.cc.set_overflow(false);
                r.pc += 3;
            }
            _ => {
                self.cpu.step(&mut self.board);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcu_matches_the_checksum_on_the_as85_label() {
        assert_eq!(
            MCU.iter()
                .fold(0_u16, |sum, &b| sum.wrapping_add(u16::from(b))),
            0x8866
        );
    }

    #[test]
    fn codec_output_matches_every_eprom_clip() {
        let mut unit = Gsp::default();
        for phrase in PHRASES {
            let sound = unit.send(format!("{}.", phrase.code).as_bytes()).unwrap();
            assert_eq!(sound.phrases, [(phrase, 7)]);
            assert_eq!(sound.samples.len(), phrase.pcm().len() + 2500);
            assert!(sound.samples[..2448].iter().all(|&b| b == 0xff));
            assert_eq!(sound.samples[2448], 0xfe);
            assert!(sound.samples[2449..2499].iter().all(|&b| b == 0xff));
            assert_eq!(sound.samples.last(), Some(&0xfe));
            let pcm = sound.recording().unwrap().pcm;
            assert_eq!(&pcm[2499..pcm.len() - 1], phrase.pcm());
        }
    }

    #[test]
    fn directory_is_interactive_and_can_read_aloud() {
        let mut unit = Gsp::default();
        let reply = unit.send(b"@E+.@A-.K").unwrap();
        assert_eq!(reply.serial, b"\r\n:@A-.\r\nGSP-AS85 V2.14\n\r>KP.\r\nMM.\r\nRL.\r\nS1.\r\nVS.\r\n\r\nGSP-AS85 V2.14\n\r>");
        assert!(reply.samples.is_empty());
        let reply = unit.send(b"+A").unwrap();
        assert_eq!(reply.samples.len(), 245212);
        assert_eq!(reply.recording().unwrap().code, "IK KP MM RL S1 VS");
        assert!(unit.in_directory());
        assert_eq!(unit.send(b"\x1b").unwrap().serial, b"\r \r:");
        assert!(!unit.in_directory());
        assert_eq!(unit.send(b"@E-.").unwrap().serial, b"@E-.");
        assert_eq!(
            unit.send(b"@A+.S").unwrap().recording().unwrap().code,
            "S1 VS"
        );
        assert!(unit.in_directory());
    }

    #[test]
    fn separator_level_and_replay_belong_to_the_box() {
        let mut unit = Gsp::default();
        let sequence = unit.send(b"@S/.@L7.RL/@L2.KP.").unwrap();
        assert_eq!(sequence.phrases, [(PHRASES[0], 7), (PHRASES[1], 2)]);
        let repeat = unit.send(b"@R.").unwrap();
        assert_eq!(sequence.samples, repeat.samples);
        assert_eq!(sequence.phrases, repeat.phrases);
        assert!(unit.send(b"@E+..@R.").unwrap().samples.is_empty());
        assert_eq!(
            unit.send(b"@L0.@L-.@L+.VS.").unwrap().phrases,
            [(PHRASES[4], 1)]
        );
        unit.send(b"@I.").unwrap();
        assert_eq!(unit.board.ram[0x60], 0);
        let full = unit
            .send(format!("{}S1.", "S1 ".repeat(19)).as_bytes())
            .unwrap();
        assert_eq!(full.phrases, [(PHRASES[5], 7); 20]);
        assert_eq!(full.samples.len(), 871800);
    }

    #[test]
    fn standalone_input_and_continuous_play_straps() {
        let mut unit = Gsp::default();
        let mut expected = Vec::new();
        for (i, phrase) in PHRASES.iter().enumerate() {
            let output = unit.execute(Input::Parallel(i as u8 + 1)).unwrap();
            assert_eq!(output.phrases, [(*phrase, 7)]);
            assert_eq!(output.samples.len(), phrase.pcm().len() + 2500);
            expected.extend_from_slice(&output.samples);
            // The automatic walk visits both the prefix and continuation.
            expected.extend_from_slice(&output.samples[2449..]);
        }
        let cycle = unit.execute(Input::Cycle).unwrap();
        assert_eq!(cycle.samples.len(), 475730);
        assert!(cycle.samples == expected);
        assert_eq!(
            cycle.phrases,
            PHRASES
                .into_iter()
                .flat_map(|p| [(p, 7); 2])
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn command_vectors_and_empty_error_recording() {
        let mut unit = Gsp::default();
        for level in 0..=7 {
            let cmd = format!("@L{level}.IK.");
            let sound = unit.send(cmd.as_bytes()).unwrap();
            assert_eq!(sound.phrases, [(PHRASES[2], level)]);
        }
        assert_eq!(unit.send(b"@L+.@P.@R.").unwrap().phrases, [(PHRASES[2], 7)]);
        assert!(unit.send(b"@L.@R.").unwrap().samples.is_empty());
        assert!(unit.send(b"@F+.XX.").unwrap().samples.is_empty());
        assert_eq!(unit.board.ram[0x6a] & 1, 1);
        assert_eq!(&BANKS[0][0x3b..=0x3c], &[0, 0]);
        unit.send(b"@F-.").unwrap();
        assert_eq!(unit.board.ram[0x6a] & 1, 0);
    }

    #[test]
    fn punctuation_terminates_a_valid_word() {
        for &end in b".,!?;:" {
            let output = Gsp::default().send(&[b'R', b'L', end]).unwrap();
            assert_eq!(output.phrases, [(PHRASES[0], 7)]);
        }
        for input in [b"rl.".as_slice(), b"RL .", b"XX."] {
            assert!(Gsp::default().send(input).unwrap().samples.is_empty());
        }
    }

    #[test]
    fn alternate_serial_strap_sends_xon_and_xoff() {
        let mut unit = Gsp::power_on(0x20);
        unit.run_until(None).unwrap();
        assert_eq!(unit.board.output.serial, [0x11, 0x11]);
        let output = unit.send(b"IK.").unwrap();
        assert!(output.serial.contains(&0x13));
        assert_eq!(output.phrases, [(PHRASES[2], 7)]);
    }

    #[test]
    fn descriptor_selects_the_codec_lead_in_and_end_byte() {
        let clip = [0x22, 0x33, 0xaa, 0x44, 0x55, 0x66, 0xfe, 0x77];
        for (mode, prefix, end) in [(0x40, 0xaa, 5), (0x80, 0xff, 7), (0xc0, 0xba, 3)] {
            let mut unit = Gsp::default();
            let bank = unit.board.banks[0].to_mut();
            // Give RL a single segment in the unused part of EPROM 1.
            bank[0x20b..0x213].copy_from_slice(&[mode, 0, 4, 0, 0xff, 0xff, 0xff, 0xff]);
            bank[0x400..0x408].copy_from_slice(&clip);
            let output = unit.send(b"RL.").unwrap();
            assert_eq!(output.samples[..50], [prefix; 50]);
            assert_eq!(output.samples[50..], clip[..end]);
        }
    }

    #[test]
    fn raw_playback_ends_on_timer_input_capture() {
        let mut unit = Gsp::power_on(0);
        unit.board.parallel = !1;
        let bank = unit.board.banks[0].to_mut();
        bank[0x20b..0x213].copy_from_slice(&[0, 0, 4, 0, 0xff, 0xff, 0xff, 0xff]);
        let clip = [0x22, 0x33, 0xaa, 0x44, 0x55, 0x66, 0xfe, 0x77];
        bank[0x400..0x408].copy_from_slice(&clip);
        unit.run_until(Some(0xf8da)).unwrap();
        assert_eq!(unit.board.ram[8], 0x10); // Timer 1 input capture enabled
        for _ in 0..clip.len() {
            unit.run_until(Some(0xf8da)).unwrap();
        }
        assert_eq!(unit.board.output.samples, clip);
        unit.interrupt(mc6801_core::VEC_TIMER_IC);
        unit.run_until(Some(0xf232)).unwrap();
        assert_eq!(unit.cpu.registers().pc, 0xf232);
        assert_eq!(unit.board.output.samples, clip);
    }

    #[test]
    fn replacement_data_can_add_a_station_key_a_recording_and_a_fallback() {
        // Change only private copies of EPROM 1 and 5. The MCU is untouched.
        let mut unit = Gsp::power_on(0x22);
        let bank = unit.board.banks[0].to_mut();
        // Move the six words and descriptors into unused space and repoint
        // both the initial-letter index and the parallel selector.
        bank.copy_within(0x1bb..0x209, 0x240);
        bank.copy_within(0x20b..0x23b, 0x300);
        for i in 0..6 {
            let index = 0x104 + 3 * i;
            let word = 0x240 + 13 * i;
            bank[index..index + 2].copy_from_slice(&(word as u16).to_be_bytes());
            let id = bank[word + 4];
            bank[word + 7..word + 9].copy_from_slice(&[0x83, (id - 1) * 8]);
        }
        bank[0x39..0x3f].copy_from_slice(&[3, 0, 3, 0x28, 3, 0x3c]);
        // V2 chains the silence, RL, silence, and KP descriptors into one word.
        bank[0x28e..0x29b].copy_from_slice(b"V2\x04\x00\x08\x00\x07\x82\xb0\x00\x00\xff\xff");
        bank.copy_within(0x300..0x310, 0x2b0);
        bank[0x2b8] = 0x87;
        bank[0x2c0..0x2c4].fill(0xff);
        // V3 chains the unused areas in EPROMs 1 and 5, crossing the last page boundary.
        bank[0x29b..0x2a8].copy_from_slice(b"V3\x04\x00\x07\x00\x08\x83\x30\x00\x00\xff\xff");
        bank[0x330..0x340]
            .copy_from_slice(b"\x80\x00\x81\x00\x87\x00\x03\x40\x87\x04\x14\xb0\xff\xff\xff\xff");
        bank[0x20..0x23].copy_from_slice(&[4, 0xff, 0xff]);
        let ramp: Vec<u8> = (0..91_916).map(|i| (i % 254) as u8).collect();
        let (first, last) = ramp.split_at(0x7ffe - 0x340);
        bank[0x340..0x7ffe].copy_from_slice(first);
        bank[0x7ffe..0x8000].fill(0xfe);
        let tail = unit.board.banks[4].to_mut();
        let split = 0x8000 - 0x14b0;
        tail[0x14b0..0x8000].copy_from_slice(&last[..split]);
        tail[0x8100..0xfffe].copy_from_slice(&last[split..]);
        tail[0xfffe..].fill(0xfe);

        let mut parallel = unit.clone();
        parallel.board.pins = 0;
        parallel.board.parallel = !7;
        parallel.run_until(Some(0xf232)).unwrap();
        unit.run_until(None).unwrap();
        let mut stock = Gsp::default();
        assert!(stock.send(b"V2.V3.").unwrap().samples.is_empty());
        for phrase in PHRASES {
            let message = format!("{}.", phrase.code);
            let original = stock.send(message.as_bytes()).unwrap();
            let updated = unit.send(message.as_bytes()).unwrap();
            assert!(original.samples == updated.samples, "{}", phrase.code);
        }
        let pair = stock.send(b"RL KP.").unwrap().samples;
        assert_eq!(unit.send(b"@E+..V2.").unwrap().samples, pair);
        assert_eq!(unit.send(b"@R.").unwrap().samples, pair);
        let clip = unit.send(b"@E+..V3.").unwrap().samples;
        let split = 2499 + first.len();
        assert_eq!(&clip[2499..split], first);
        assert_eq!(clip[split], 0xfe);
        assert_eq!(clip[split + 1..split + 51], [0xff; 50]);
        assert_eq!(&clip[split + 51..clip.len() - 1], last);
        assert_eq!(parallel.board.output.samples, clip);
        assert_eq!(
            unit.send(b"@F+.XX.").unwrap().samples,
            stock.send(b"S1.").unwrap().samples
        );
        assert!(unit.send(b"@F-.XX.").unwrap().samples.is_empty());
        let directory = unit.send(b"@A-.A").unwrap().serial;
        assert!(
            directory
                .escape_ascii()
                .to_string()
                .contains(r"VS.\r\nV2.\r\nV3.")
        );
    }

    #[test]
    fn full_phrase_queue_has_a_rom_stack_bug_and_resets_cleanly() {
        let mut unit = Gsp::default();
        let twenty = format!("{}IK.", "IK ".repeat(19));
        assert_eq!(unit.send(twenty.as_bytes()).unwrap().phrases.len(), 20);

        // F533/F534 push the descriptor. F539 branches directly to RTS at F556
        // when the queue pointer reaches FD, leaving those two bytes on the stack.
        assert_eq!(
            &MCU[0x533..0x53b],
            &[0x36, 0x37, 0xd6, 0xb1, 0xc1, 0xfd, 0x2c, 0x1b]
        );
        assert_eq!(MCU[0x556], 0x39);
        let twenty_one = format!("{}IK.", "IK ".repeat(20));
        assert!(unit.send(twenty_one.as_bytes()).is_err());
        assert_eq!(unit.send(b"IK.").unwrap().phrases, [(PHRASES[2], 7)]);
    }

    #[test]
    fn replay_of_missing_fallback_is_bounded_and_resets_cleanly() {
        let mut unit = Gsp::default();
        assert_eq!(&BANKS[0][0x3b..0x3d], &[0, 0]);
        assert!(unit.send(b"@F+.XX.").unwrap().samples.is_empty());
        // F924 marks one queued phrase before F92D checks the null fallback.
        // Replay uses that count at F8A1 and loads descriptor zero at F8B1.
        assert_eq!(unit.board.ram[0xb1], 0xd7);
        assert_eq!(unit.board.ram[0xb6], 0xd7);
        assert_eq!(&unit.board.ram[0xd5..0xd7], &[0, 0]);
        assert!(unit.send(b"@R.").is_err());
        assert_eq!(unit.send(b"IK.").unwrap().phrases, [(PHRASES[2], 7)]);
    }
}
