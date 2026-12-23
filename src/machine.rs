//! ULAM-H0G controller, modem UART, and the two LCD shift chains.
mod artwork;
#[cfg(test)]
mod firmware_tests;
#[cfg(test)]
mod fuzz_tests;
mod ports;
pub mod probe;

use crate::speech::{Phrase, Recording};
pub(crate) use ports::{ACK0, ACK1, NAK, checksum};
use ports::{Modem, SpeechPort, Timer};
use std::{collections::VecDeque, sync::OnceLock};
use x80_core::{
    Bus, Control, MemoryAccess,
    i8085::{I8085, Inputs},
};

const CPU_HZ: u64 = 3_072_000;
/// Group bytes less than 50 ms apart into a single line.
pub const SERIAL_GAP: u64 = CPU_HZ / 20;
const TIMER_HZ: u64 = 150;
/// Two sets of 22 periods at the ROM's normal reload value.
pub const MINUTE_SECONDS: f64 = 44. * 205. / TIMER_HZ as f64;
const MODEM_POLL: u16 = 0x05a2;
const PROGRAM: &[u8; 32768] = include_bytes!("../roms/program.bin");
pub const TEXT: &[u8; 8192] = include_bytes!("../roms/textdata.bin");

/// One LCD column has twelve upper and eleven lower electrodes, in wire order.
pub type Line = [u32; 96];

#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    pub lines: [Line; 2],
    pub info: [u32; 48],
}

impl Default for Display {
    fn default() -> Self {
        Self {
            lines: [[0; 96]; 2],
            info: [0; 48],
        }
    }
}

#[derive(Clone, Default)]
struct Lcd {
    data: u8,
    control: u8,
    upper: VecDeque<u8>,
    lower: VecDeque<u8>,
    shifted: bool,
    front: Display,
    rear: Display,
    startup: Vec<(u64, Line)>,
    #[cfg(test)]
    transfers: Vec<u64>,
    booting: bool,
}

impl Lcd {
    fn face(&self, rear: bool) -> &Display {
        if rear { &self.rear } else { &self.front }
    }

    fn clock(&mut self, value: u8) {
        let edges = value & !self.control;
        self.control = value;
        if edges & 1 != 0 {
            if self.upper.len() == 1280 {
                self.upper.pop_front();
            }
            self.upper.push_back(self.data & 1);
            self.shifted = true;
        }
        if edges & 2 != 0 {
            if self.lower.len() == 1280 {
                self.lower.pop_front();
            }
            self.lower.push_back(self.data & 1);
            self.shifted = true;
        }
    }

    fn data(&mut self, value: u8, now: u64) {
        self.data = value;
        let row = value >> 1;
        if row == 0 {
            return;
        }
        // The physical shift chains retain their bits between latches.
        while self.upper.len() < 1280 {
            self.upper.push_front(0);
        }
        while self.lower.len() < 1280 {
            self.lower.push_front(0);
        }
        let upper = self.upper.make_contiguous();
        let lower = self.lower.make_contiguous();
        if self.control & 4 == 0 {
            self.front.latch(row, upper, lower);
            if self.booting && row == 1 {
                self.startup.push((now, self.front.lines[0]));
            }
        } else {
            self.rear.latch(row, upper, lower);
        }
        self.shifted = false;
    }
}

impl Display {
    pub fn latch(&mut self, row: u8, upper: &[u8], lower: &[u8]) {
        let dst: &mut [u32] = match row {
            1 => &mut self.lines[0],
            2 => &mut self.lines[1],
            4 => &mut self.info,
            _ => return,
        };
        // Each driver shifts 320 bits per module, including unused outputs.
        // Upper columns arrive right to left, lower columns left to right.
        // Only the last chain length survives, including on the first SPI
        // transfer where the Teensy sends a dummy byte before the row.
        let n = dst.len() / 24 * 320;
        let upper = &upper[upper.len() - n..];
        let lower = &lower[lower.len() - n..];
        let width = dst.len();
        for (x, column) in dst.iter_mut().enumerate() {
            let r = width - 1 - x;
            let top = (r / 6) * 80 + 4 + (r % 6) * 12;
            let gap = match x % 24 {
                0..=3 => 36,
                4..=13 => 41,
                _ => 51,
            };
            let bottom = (x / 24) * 320 + gap + (x % 24) * 11;
            *column = bits(&upper[top..top + 12]) | bits(&lower[bottom..bottom + 11]) << 12;
        }
    }
}

fn bits(wire: &[u8]) -> u32 {
    wire.iter()
        .rev()
        .fold(0, |acc, &bit| acc * 2 + u32::from(bit))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Serial {
    ToStation,
    FromStation,
    ToSpeech,
    FromSpeech,
}

#[derive(Clone, Copy)]
pub struct SerialByte {
    pub cycles: u64,
    pub direction: Serial,
    pub byte: u8,
}

#[derive(Clone)]
struct Board {
    memory: Box<[u8]>,
    cycles: u64,
    switches: u8,
    trace: Option<probe::Trace>,
    serial: VecDeque<SerialByte>,
    lcd: Lcd,
    modem: Modem,
    timer: Timer,
    handling_timer: bool,
    speech: SpeechPort,
}

impl Board {
    fn serial(&mut self, direction: Serial, byte: u8) {
        if let Some(trace) = &mut self.trace {
            trace.serial(self.cycles, direction, byte);
            return;
        }
        // Bound pending traffic even across long simulated time steps.
        if self.serial.len() == 8192 {
            self.serial.pop_front();
        }
        self.serial.push_back(SerialByte {
            cycles: self.cycles,
            direction,
            byte,
        });
    }
}

impl Bus for Board {
    fn read(&mut self, address: u16, _: MemoryAccess) -> u8 {
        self.memory[address as usize]
    }
    fn write(&mut self, address: u16, value: u8, _: MemoryAccess) {
        if address >= 0x8000 {
            self.memory[address as usize] = value;
        }
    }
    fn input(&mut self, port: u8) -> u8 {
        match port {
            0x10 | 0x20 => {
                let (direction, byte) = if port == 0x10 {
                    (Serial::FromStation, self.modem.read(self.cycles))
                } else {
                    (Serial::FromSpeech, self.speech.read(self.cycles))
                };
                if let Some(byte) = byte {
                    self.serial(direction, byte);
                }
                byte.unwrap_or(0)
            }
            0x11 => self.modem.status(self.cycles),
            0x21 => self.speech.status(self.cycles),
            0x40 => {
                let status = self.timer.status(self.cycles);
                self.handling_timer |= status != 0;
                status
            }
            0x41 => self.switches,
            0x43 => self.lcd.control,
            _ => 0,
        }
    }
    fn output(&mut self, port: u8, value: u8) {
        match port {
            0x10 => {
                self.modem.write(value, self.cycles);
                self.serial(Serial::ToStation, value);
            }
            0x20 => {
                self.serial(Serial::ToSpeech, value);
                if let Some(recording) = self.speech.write(value, self.cycles)
                    && let Some(trace) = &mut self.trace
                {
                    trace.audio(self.cycles + ports::SPEECH_BYTE, recording);
                }
            }
            0x40 | 0x44 | 0x45 => self.timer.write(port, value, self.cycles),
            0x42 => {
                self.lcd.data(value, self.cycles);
                if value > 1
                    && let Some(trace) = &mut self.trace
                {
                    let rear = self.lcd.control & 4 != 0;
                    trace.latch(self.cycles, rear, value >> 1, self.lcd.face(rear));
                }
            }
            0x43 => {
                #[cfg(test)]
                if self.lcd.booting && value & !self.lcd.control & 3 != 0 && !self.lcd.shifted {
                    self.lcd.transfers.push(self.cycles);
                }
                self.lcd.clock(value);
            }
            _ => {}
        }
    }
}

impl Inputs for Board {}
impl Control for Board {}

#[derive(Clone)]
pub struct Machine {
    cpu: I8085,
    board: Board,
    queued: VecDeque<Packet>,
    repeating: VecDeque<Packet>,
    transmitting: bool,
    completed: u64,
    target: f64,
}

impl Machine {
    pub fn initial() -> &'static Self {
        static BOOT: OnceLock<Machine> = OnceLock::new();
        BOOT.get_or_init(|| Self::power_on(true, None))
    }

    pub fn boot() -> Self {
        let mut sign = Self::initial().clone();
        sign.board.serial.clear();
        sign
    }

    pub fn boot_serial(from: f64, to: f64) -> impl Iterator<Item = SerialByte> {
        let start = (from * CPU_HZ as f64).round() as u64;
        let end = (to * CPU_HZ as f64).round() as u64;
        Self::initial()
            .board
            .serial
            .iter()
            .copied()
            .filter(move |event| start < event.cycles && event.cycles <= end)
    }

    pub fn drain_serial(&mut self) -> impl Iterator<Item = SerialByte> {
        self.board.serial.drain(..)
    }

    #[cfg(test)]
    fn without_speech() -> Self {
        static UNPLUGGED: OnceLock<Machine> = OnceLock::new();
        UNPLUGGED
            .get_or_init(|| Self::power_on(false, None))
            .clone()
    }

    pub fn stored_rows(&self) -> [[Option<&[u8]>; 100]; 2] {
        let bank = &self.board.memory[0xc000..0xe000];
        let records = bank.get(text_records(bank)).unwrap_or_default();
        let mut rows = [[None; 100]; 2];
        // The ROM appends revisions and recalls the newest match for each row and key.
        for record in records.split(|&b| b == 2) {
            if let [
                row @ b'1'..=b'2',
                b'B',
                tens @ b'0'..=b'9',
                ones @ b'0'..=b'9',
                text @ ..,
            ] = record
            {
                let id = (tens - b'0') * 10 + (ones - b'0');
                if id != 0 {
                    rows[(row - b'1') as usize][id as usize] = Some(text);
                }
            }
        }
        rows
    }

    pub fn for_loop() -> (Self, Vec<Message>) {
        let mut sign = Self::boot();
        let mut bank = messages();
        // E finds only the newest 08. Give older pairs unused keys in this sign's copy.
        let mut rows = sign.board.memory[0xc000..0xe000][text_records(TEXT)]
            .split_mut(|&b| b == 2)
            .collect::<Vec<_>>();
        let revisions = bank
            .iter_mut()
            .zip(rows.as_chunks_mut::<2>().0)
            .rev()
            .filter(|(message, _)| message.number == 8);
        for (key, (message, pair)) in (81..).zip(revisions.skip(1)) {
            message.loop_key = key;
            let digits = key.to_string();
            for row in pair {
                row[2..4].copy_from_slice(digits.as_bytes());
            }
        }
        (sign, bank)
    }

    pub fn boot_duration() -> f64 {
        Self::initial().board.cycles as f64 / CPU_HZ as f64
    }

    pub fn next_boot_change(seconds: f64) -> f64 {
        Self::initial()
            .board
            .lcd
            .startup
            .iter()
            .map(|(at, _)| *at as f64 / CPU_HZ as f64)
            .find(|&at| at > seconds)
            .unwrap_or_else(Self::boot_duration)
    }

    pub fn boot_frame(seconds: f64) -> Display {
        let mut frame = Display::default();
        let now = (seconds * CPU_HZ as f64).round() as u64;
        if let Some((_, line)) = Self::initial()
            .board
            .lcd
            .startup
            .iter()
            .rev()
            .find(|(at, _)| *at <= now)
        {
            frame.lines[0] = *line;
        }
        frame
    }

    fn power_on(speech: bool, trace: Option<probe::Trace>) -> Self {
        let mut memory = vec![0; 65536].into_boxed_slice();
        memory[..0x8000].copy_from_slice(PROGRAM);
        memory[0xc000..0xe000].copy_from_slice(TEXT);
        let mut board = Board {
            memory,
            cycles: 0,
            trace,
            serial: VecDeque::new(),
            switches: 1, // Address 00, checksum enabled
            lcd: Lcd {
                booting: true,
                ..Default::default()
            },
            modem: Modem::default(),
            timer: Timer::default(),
            handling_timer: false,
            speech: SpeechPort::new(speech),
        };
        let mut cpu = I8085::default();
        while cpu.registers().pc != MODEM_POLL {
            board.cycles += cpu.step(&mut board).cycles;
        }
        board.lcd.booting = false;
        board.handling_timer = false;
        Self {
            completed: board.cycles,
            target: board.cycles as f64,
            cpu,
            board,
            queued: VecDeque::new(),
            repeating: VecDeque::new(),
            transmitting: false,
        }
    }

    pub fn transmit(&mut self, packet: Packet) {
        self.repeating.clear();
        self.queued.push_back(packet);
    }

    pub fn repeat(&mut self, frames: Vec<Packet>) {
        self.repeating = frames.into();
    }

    fn next_packet(&mut self) -> Option<Packet> {
        self.queued.pop_front().or_else(|| {
            let frame = self.repeating.front()?.clone();
            self.repeating.rotate_left(1);
            Some(frame)
        })
    }

    /// Very short playlist entries can expire before their transmission starts.
    pub fn set_departure(&mut self, packet: Packet) {
        self.queued.clear();
        self.transmit(packet);
    }

    pub fn wait_for_modem(&mut self) {
        // Stop queued writes and the marquee, keeping the sign's message bank.
        self.queued.clear();
        self.transmit(Packet::parse("0200400N").unwrap());
    }

    pub fn fallback_active(&self) -> bool {
        // The ROM sets status F2 at 0921 after drawing both idle rows.
        // Requesting status over the modem would reset the inactivity timer.
        self.board.memory[0xbeb2] == b'2'
    }

    pub fn busy(&self) -> bool {
        self.transmitting || !self.queued.is_empty() || !self.repeating.is_empty()
    }

    fn step(&mut self) {
        if self.cpu.registers().pc == MODEM_POLL
            && !self.transmitting
            && let Some(packet) = self.next_packet()
        {
            self.board.modem.start(packet, self.board.cycles);
            self.transmitting = true;
        }
        self.board.cycles += self.cpu.step(&mut self.board).cycles;
        let pc = self.cpu.registers().pc;
        if pc == 0x0777 {
            self.board.modem.acknowledge();
        }
        if let Some(trace) = &mut self.board.trace {
            match pc {
                0x0264 => trace.note(self.board.cycles, "ROM receive timeout"),
                0x0a2d if self.cpu.registers().a == 6 => {
                    trace.note(self.board.cycles, "ROM abandoned EOT wait after ACK");
                }
                _ => {}
            }
        }
        if pc == MODEM_POLL {
            self.board.handling_timer = false;
            if self.transmitting && self.board.modem.finished(self.board.cycles) {
                self.transmitting = false;
                self.completed = self.board.cycles;
            }
        }
    }

    #[cfg(test)]
    pub fn send(&mut self, packet: Packet) {
        probe::send(self, packet);
    }

    /// Run pending transfers without advancing the controller while idle.
    pub fn advance_pending(&mut self, dt: f64) {
        self.target += dt * CPU_HZ as f64;
        self.run_pending(self.target.round() as u64);
    }

    fn run_pending(&mut self, end: u64) {
        while self.busy() && self.board.cycles < end {
            self.step();
        }
        if !self.busy() {
            self.target = self.board.cycles as f64;
        }
    }

    /// Sleep through empty polls, but show each latch during a transmission or redraw.
    pub fn wake_after(&self) -> f64 {
        if self.busy() || self.board.handling_timer {
            return 0.;
        }
        let deadline = self.board.timer.deadline.unwrap();
        deadline.saturating_sub(self.board.cycles) as f64 / CPU_HZ as f64
    }

    pub fn elapsed(&self) -> f64 {
        (self.board.cycles - self.completed) as f64 / CPU_HZ as f64
    }

    pub fn advance(&mut self, dt: f64) -> Option<Recording> {
        self.run_for(dt);
        self.take_recording()
    }

    pub fn take_recording(&mut self) -> Option<Recording> {
        self.board.speech.take_recording(self.board.cycles)
    }

    pub fn run_for(&mut self, dt: f64) {
        // Keep sub-cycle fractions and charge the next frame for any instruction overrun.
        self.target += dt * CPU_HZ as f64;
        let end = self.target.round() as u64;
        let mut last_poll = None;
        while self.board.cycles < end {
            if self.cpu.registers().pc == MODEM_POLL && !self.busy() {
                let deadline = self.board.timer.deadline.unwrap();
                let now = self.board.cycles;
                // Run one empty poll to settle the registers. Subsequent polls repeat
                // exactly until a byte arrives or the 8155 reaches terminal count.
                if let Some((start, previous_deadline)) = last_poll
                    && previous_deadline == deadline
                {
                    let period = now - start;
                    let polls = end.min(deadline).saturating_sub(now) / period;
                    self.board.cycles += polls * period;
                    if self.board.cycles == end {
                        break;
                    }
                }
                last_poll = Some((self.board.cycles, deadline));
            }
            self.step();
        }
    }

    pub fn display(&self) -> &Display {
        &self.board.lcd.front
    }

    pub fn face(&self, rear: bool) -> &Display {
        self.board.lcd.face(rear)
    }

    pub fn take_reply(&mut self) -> Option<Result<Vec<u8>, &'static str>> {
        self.board.modem.replies.pop_front()
    }
}

#[derive(Clone, Debug)]
pub struct Message {
    pub number: u8,
    pub loop_key: u8,
    pub text: [String; 2],
}

fn text_records(bank: &[u8]) -> std::ops::Range<usize> {
    let end = u16::from_le_bytes([bank[4], bank[5]]);
    17..end.saturating_sub(0xc000) as usize
}

pub fn messages() -> Vec<Message> {
    let records = TEXT[text_records(TEXT)]
        .split(|&b| b == 2)
        .collect::<Vec<_>>();
    records
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let number = (pair[0][2] - b'0') * 10 + pair[0][3] - b'0';
            Message {
                number,
                loop_key: number,
                text: std::array::from_fn(|i| decode_text(&pair[i][4..])),
            }
        })
        .collect()
}

fn glyph(byte: u8) -> &'static [u8] {
    let at = 0x6800 + 24 * usize::from(byte);
    &PROGRAM[at..at + 24]
}

pub fn decode_text(bytes: &[u8]) -> String {
    bytes
        .iter()
        .filter(|&&b| !matches!(b, 0x19 | 0x1a))
        .map(|&b| match b {
            b'[' => 'Ä',
            b'\\' => 'Ö',
            b']' => 'Å',
            b'^' => 'Ü',
            b'{' => 'ä',
            b'|' => 'ö',
            b'}' => 'å',
            b'~' => 'ü',
            0x60 => 'é',
            0x7f => '█',
            _ => b as char,
        })
        .collect()
}

fn encode(c: char) -> u8 {
    match c {
        'Ü' => b'^',
        'ü' => b'~',
        'é' => b'`',
        '█' | '\x7f' => 0x7f,
        '\t' | '\x19' | '\x1a' => c as u8,
        'Ä' => b'[',
        'Ö' => b'\\',
        'Å' => b']',
        'ä' => b'{',
        'ö' => b'|',
        'å' => b'}',
        '–' | '—' => b'-',
        '‘' | '’' => b'\'',
        '“' | '”' => b'"',
        ' '..='~' => c as u8,
        _ => b'?',
    }
}

// SKANDI gives é the same outer columns as e but different spacing masks.
fn accent_spacing(a: u8, b: u8, font: char) -> Option<u8> {
    if a < b' ' || b < b' ' || (a != b'`' && b != b'`') {
        return None;
    }
    let gap = |a, b| (glyph(a)[1] >> 3) & glyph(b)[1] & 7 != 0;
    let base = |c| if c == b'`' { b'e' } else { c };
    match (gap(a, b), gap(base(a), base(b))) {
        (false, true) => Some(0x19),
        // In the spaced font SUB advances a column instead of closing the gap.
        (true, false) if font != 's' => Some(0x1a),
        _ => None,
    }
}

fn spaced_line(plain: &[u8], font: char, align: char) -> Option<(Vec<u8>, TextLayout)> {
    if font == 'b' || !plain.contains(&b'`') {
        return None;
    }
    let mut spaced = vec![plain[0]];
    for &[a, b] in plain.array_windows() {
        spaced.extend(accent_spacing(a, b, font));
        spaced.push(b);
    }
    if spaced.len() == plain.len() {
        return None;
    }
    // The automatic fallback draws each control byte as an empty fixed cell.
    let layout = Machine::layout(&spaced, font, align);
    (layout != TextLayout::Fixed).then_some((spaced, layout))
}

fn encode_line(text: &str, font: char, align: char) -> Vec<u8> {
    let plain: Vec<_> = text.chars().take(Packet::TEXT_LIMIT).map(encode).collect();
    spaced_line(&plain, font, align).map_or(plain, |(bytes, _)| bytes)
}

#[derive(PartialEq)]
enum TextLayout {
    Complete,
    Clipped,
    Fixed,
}

impl Machine {
    #[cfg(test)]
    /// E selects the Finnish and Swedish EEPROM records and a pair of auxiliary modules.
    pub fn departure(&mut self, number: u8, minutes: u8, train: u8) -> Display {
        self.send(Packet::departure(number, minutes, train, false));
        self.display().clone()
    }

    // Offscreen measurements and the modified sign use the ROM's text routine directly.
    fn text_renderer(text: &[u8], font: char, align: char) -> Self {
        const DRAW_TEXT: u16 = 0x0b31;
        const PAYLOAD: usize = 0xbc93;
        let mut sign = Self::boot();
        sign.cpu.registers_mut().pc = DRAW_TEXT;
        sign.board.memory[0xbc8b..0xbc8d].copy_from_slice(b"12"); // Front, upper row
        sign.board.memory[0xbc90] = font as u8;
        sign.board.memory[0xbc91] = align as u8;
        sign.board.memory[PAYLOAD..PAYLOAD + text.len()].copy_from_slice(text);
        sign.board.memory[PAYLOAD + text.len()] = 3; // ETX
        sign
    }

    pub fn scroll_tile(text: &str, font: char) -> Line {
        let mut sign = Self::text_renderer(&encode_line(text, font, 'l'), font, 'l');
        const DRAWN: u16 = 0x0bdb;
        while sign.cpu.registers().pc != DRAWN {
            sign.step();
        }
        sign.display().lines[0]
    }

    fn layout(text: &[u8], font: char, align: char) -> TextLayout {
        const END_OF_TEXT: u16 = 0x4a23;
        const DRAW_PROPORTIONAL: u16 = 0x58a6;
        const DRAW_FIXED: u16 = 0x58ac;
        let mut sign = Self::text_renderer(text, font, align);
        loop {
            match sign.cpu.registers().pc {
                END_OF_TEXT => return TextLayout::Complete,
                // Drawing starts without reaching the terminator when the last module fills up.
                DRAW_PROPORTIONAL => return TextLayout::Clipped,
                DRAW_FIXED => return TextLayout::Fixed,
                _ => sign.step(),
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn text_fits(text: &[char]) -> bool {
        if text.len() > Packet::TEXT_LIMIT {
            return false;
        }
        let plain: Vec<_> = text.iter().copied().map(encode).collect();
        if let Some((_, layout)) = spaced_line(&plain, '0', 'l') {
            return layout == TextLayout::Complete;
        }
        match Self::layout(&plain, '0', 'l') {
            TextLayout::Complete => true,
            TextLayout::Clipped => false,
            TextLayout::Fixed => plain.len() <= 20,
        }
    }

    #[cfg(test)]
    pub fn text(&mut self, row: usize, text: &str, font: char, align: char) -> Line {
        self.send(Packet::text(row, text, font, align));
        self.display().lines[row]
    }
}

#[derive(Clone)]
pub enum Packet {
    Write(Vec<u8>),
    Read,
}

impl Packet {
    // 32 characters plus at most 31 spacing controls fit the 72-byte text budget.
    pub const TEXT_LIMIT: usize = 32;

    pub fn text(row: usize, text: &str, font: char, align: char) -> Self {
        let mut body = format!("{}2000{font}{align}T", row + 1).into_bytes();
        body.extend(encode_line(text, font, align));
        Self::Write(body)
    }

    pub fn check_marquee(text: &str, fine: bool) -> Result<(), &'static str> {
        if text.trim().is_empty()
            || text.chars().count() > 512
            || text.contains(['\t', '\x19', '\x1a'])
        {
            return Err("Supply up to 512 characters without spacing controls");
        }
        if !fine
            && ["/-", "/–", "/—"]
                .iter()
                .any(|marker| text.contains(marker))
        {
            return Err("Use six-column steps to display the ROM’s /- marker literally");
        }
        Ok(())
    }

    /// Five fixed cells occupy one 24-column module. Move a whole module so
    /// the four-column fifth cell always contains the same part of a word.
    pub fn marquee(text: &str, fine: bool) -> Vec<Self> {
        let mut tape: Vec<u8> = text.chars().map(encode).collect();
        let (step, width) = if fine { (1, 16) } else { (5, 20) };
        tape.resize(
            (tape.len().next_multiple_of(step) + width / 4).max(width),
            b' ',
        );
        let length = tape.len();
        tape.extend_from_within(..width - step);
        (0..length)
            .step_by(step)
            .map(|start| {
                let window = &tape[start..start + width];
                if fine {
                    return artwork::fine_window(window);
                }
                let mut body = b"12000blT".to_vec();
                body.extend_from_slice(window);
                Self::Write(body)
            })
            .collect()
    }

    pub fn minutes(minutes: [Option<u8>; 2]) -> Self {
        Self::panels(minutes.map(|value| match value {
            Some(n) if n > 0 => format!("  0:{n:02}"),
            _ => String::new(),
        }))
    }

    pub fn panels([top, bottom]: [String; 2]) -> Self {
        // The ROM uses a tab to advance to the second 24-column module.
        Self::Write(format!("32000nlT{top}\t{bottom}").into_bytes())
    }

    pub fn record(number: u8, row: usize, text: &str) -> Self {
        let mut body = format!("{}B004{number:02}D", row + 1).into_bytes();
        body.extend(encode_line(text, '0', 'l'));
        Self::Write(body)
    }

    pub fn departure(number: u8, minutes: u8, train: u8, blink: bool) -> Self {
        Self::departure_with_speech([number; 2], minutes, train, blink, None)
    }

    pub fn departure_with_speech(
        [upper, lower]: [u8; 2],
        minutes: u8,
        train: u8,
        blink: bool,
        phrase: Option<Phrase>,
    ) -> Self {
        let symbol = u8::from(blink) * 10 + train;
        let (code, suffix) = phrase.map_or(("00", "00"), |p| (p.code, "30"));
        Self::Write(
            format!("0200400E{minutes:02}{symbol:02}{upper:02}{lower:02}{code}{suffix}")
                .into_bytes(),
        )
    }

    pub fn parse(body: &str) -> Result<Self, String> {
        Self::fields(body.as_bytes())?;
        Ok(Self::Write(body.as_bytes().to_vec()))
    }

    pub fn fields(bytes: &[u8]) -> Result<(&[u8], &[u8]), String> {
        let Some((header, payload)) = bytes.split_at_checked(8) else {
            return Err("Missing controller packet header".into());
        };
        let face = matches!(header[1], b'1'..=b'3');
        let printable = |b: &u8| (32..=126).contains(b);
        let text = payload.len() <= 118
            && payload
                .iter()
                .all(|b| matches!(b, 9 | 0x19 | 0x1a | 32..=127));
        let valid = match header[7] {
            b'T' => face && matches!(header[0], b'1'..=b'3') && text,
            b'N' => face && matches!(header[0], b'0'..=b'3') && matches!(payload, b"" | b"00"),
            b'D' => matches!(header[0], b'1' | b'2') && header[1] == b'B' && text,
            b'E' => {
                face && payload.len() == 12
                    && payload.iter().all(printable)
                    && matches!(payload[2], b'0' | b'1')
                    && matches!(payload[3], b'0'..=b'6')
            }
            b'L' | b'S' => matches!(payload, b"" | b"00"),
            _ => false,
        };
        if !valid || !header.iter().all(printable) {
            return Err("Expected a 7-bit T, E, N, D, S, or L packet".into());
        }
        Ok((header, payload))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_poll_cycles() {
        let mut m = Machine::boot();
        let now = m.board.cycles;
        m.step();
        while m.cpu.registers().pc != MODEM_POLL {
            m.step();
        }
        assert_eq!(m.board.cycles - now, 220);
    }

    #[test]
    fn boot_timing_without_speech_matches_hardware() {
        // First clock of each transfer, in microseconds on the Hacklab capture.
        let captured = [
            6_891_120, 7_072_736, 7_254_359, 7_361_368, 7_542_988, 7_724_610, 7_997_096,
            13_030_405, 13_212_024, 13_393_646, 13_500_657, 13_682_272, 13_863_895, 14_075_228,
            15_717_197, 17_363_667, 20_854_476, 21_036_084, 21_217_697, 21_324_686, 21_506_296,
            21_687_907,
        ];
        let actual = &Machine::without_speech().board.lcd.transfers;
        assert_eq!(actual.len(), captured.len());
        for (i, &start) in actual.iter().enumerate() {
            let time = (start - actual[0]) * 1_000_000 / CPU_HZ;
            assert!(
                time.abs_diff(captured[i] - captured[0]) < 3000,
                "transfer {i}: {time} µs"
            );
        }
    }

    #[test]
    fn boot_without_speech_matches_logic_traces() {
        let m = Machine::without_speech();
        // Polynomial fingerprints of the 2208 data writes in 3-ulam-hog and print-spa{2,1,0}.
        let actual: Vec<u64> = m
            .board
            .lcd
            .startup
            .iter()
            .map(|(_, row)| row)
            .filter(|row| **row != [0; 96])
            .map(|row| {
                let upper = row
                    .iter()
                    .rev()
                    .flat_map(|x| (0..12).map(move |b| (x >> b) & 1));
                let lower = row.iter().flat_map(|x| (12..23).map(move |b| (x >> b) & 1));
                upper
                    .chain(lower)
                    .fold(0u64, |h, b| h.wrapping_mul(31) + u64::from(b))
            })
            .collect();
        assert_eq!(
            actual,
            [
                0xcc440e20c3f005bc,
                0xc5cc0e2f3ad63fa4,
                0x7fca1d1f71004265,
                0x3bb268f78dead023
            ]
        );
    }

    #[test]
    fn messages_and_direct_text() {
        let mut m = Machine::boot();
        let bank = messages();
        assert_eq!(bank.len(), 26);
        for msg in bank {
            let display = m.departure(msg.number, 2, 6);
            for (i, text) in msg.text.iter().enumerate() {
                let line = m.text(i, text, '0', 'l');
                assert_ne!(line, [0; 96], "{text}");
                if msg.number != 8 {
                    assert_eq!(line, display.lines[i], "{text}");
                }
            }
        }
        let empty = m.departure(0, 0, 0);
        assert_eq!(empty, Display::default());
        let x = m.departure(11, 2, 6);
        for t in 0..=6 {
            let y = m.departure(11, 0, t);
            assert_eq!(y.info[..24], [0; 24]);
            assert_eq!(
                y.info[24..].iter().map(|x| x.count_ones()).sum::<u32>(),
                [0, 142, 142, 142, 230, 230, 318][t as usize]
            );
        }
        assert!(x.info[24..].iter().all(|&x| x != 0));
    }

    #[test]
    fn exercise_custom_inputs() {
        let mut machine = Machine::boot();
        for align in ['m', 'l', 'r', 'z'] {
            for font in ['0', 'n', 's', 'b'] {
                for txt in [
                    "",
                    " ",
                    "ÅÄÖ åäö",
                    "p",
                    "WMWMWMWMWMWMWMWMWMWMWMWMWMWMWMWM",
                    "Abc",
                    "\"#¤%&/()=?",
                    "`{|}~",
                    "33333333333333333333333333333333",
                    "Työmaa-alue.   Ei kulkua.   1234",
                ] {
                    let v = machine.text(0, txt, font, align);
                    assert_eq!(v == [0; 96], txt.trim().is_empty(), "{align}{font} {txt}");
                }
            }
        }
    }

    #[test]
    fn tapiola_rows_latch_separately() {
        let mut sign = Machine::boot();
        let mut reference = Machine::boot();
        let lines = ["  Tapiolaan", "  Till Hagalund"];
        for (row, line) in lines.iter().enumerate() {
            sign.transmit(Packet::record(50, row, line));
        }
        sign.advance(2.100);
        assert!(sign.busy());
        sign.advance(0.002);
        assert!(!sign.busy());
        sign.transmit(Packet::departure(50, 2, 4, false));
        sign.advance(1.256);
        assert_eq!(*sign.display(), Display::default());
        sign.advance(0.001);
        assert_eq!(
            sign.display().lines[0],
            reference.text(0, lines[0], '0', 'l')
        );
        sign.advance(0.414);
        assert_eq!(sign.display().lines[1], [0; 96]);
        sign.advance(0.002);
        assert_eq!(
            sign.display().lines[1],
            reference.text(1, lines[1], '0', 'l')
        );
        sign.advance(0.206);
        assert_eq!(sign.display().info, [0; 48]);
        sign.advance(0.001);
        assert_eq!(sign.display().info, reference.departure(0, 2, 4).info);
        assert!(!sign.busy());
    }

    #[test]
    fn timer_and_lcd_draw_time_both_affect_the_countdown() {
        let mut sign = Machine::boot();
        let mut reference = Machine::boot();
        sign.send(Packet::departure(11, 2, 4, false));
        let two = sign.display().info;
        sign.advance(60.34);
        assert_eq!(sign.display().info, two);
        sign.advance(0.01);
        let one = reference.departure(11, 1, 4).info;
        assert_eq!(sign.display().info, one);
        sign.advance(60.13);
        assert_eq!(sign.display().info, one);
        sign.advance(0.01);
        assert_eq!(sign.display().info, reference.departure(11, 0, 4).info);
    }

    #[test]
    fn empty_poll_skips_match_single_steps_across_frame_boundaries() {
        let mut sign = Machine::boot();
        sign.send(Packet::departure(20, 0, 4, true));
        let mut reference = sign.clone();
        let mut elapsed = 0.;
        let start = sign.board.cycles;
        for dt in [0.00001, 0.1, 1.2667, 0.18, 1.397, 0.41] {
            elapsed += dt;
            sign.advance(dt);
            let end = start + (elapsed * CPU_HZ as f64).round() as u64;
            while reference.board.cycles < end {
                reference.step();
            }
            assert_eq!(sign.board.cycles, reference.board.cycles);
            assert_eq!(sign.cpu, reference.cpu);
            assert_eq!(sign.display(), reference.display());
            assert_eq!(sign.board.timer.deadline, reference.board.timer.deadline);
        }
    }

    #[test]
    fn native_session() {
        let mut link = Machine::boot();
        let mut m = Machine::boot();
        link.transmit(Packet::parse("0200400E02062323MM30").unwrap());
        let voice = link.advance(3.);
        assert_eq!(voice.unwrap().code, "MM");
        assert_eq!(*link.display(), m.departure(23, 2, 6));
        link.advance(60.01);
        assert_eq!(*link.display(), m.departure(23, 1, 6));
        link.advance(123.);
        assert_eq!(*link.display(), m.departure(1, 0, 0));
        link.transmit(Packet::parse("1B00450DHello").unwrap());
        link.transmit(Packet::parse("0200400E000050000000").unwrap());
        link.advance(4.);
        assert_eq!(link.display().lines[0], m.text(0, "Hello", '0', 'l'));
        link.transmit(Packet::parse("0200400N").unwrap());
        link.advance(3.);
        assert_eq!(*link.display(), Display::default());
    }
}
