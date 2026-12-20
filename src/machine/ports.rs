//! Timing of the 8155 and the two 8251s in the modes selected by the ROM.
use super::{CPU_HZ, Packet, TIMER_HZ};
use crate::speech::{PHRASES, Phrase};
use std::collections::VecDeque;

const TIMER_CLOCK: u64 = CPU_HZ / TIMER_HZ;
// Both 7E1 and 8N1 take ten bit times per character.
const MODEM_BYTE: u64 = CPU_HZ * 10 / 600;
const SPEECH_BYTE: u64 = CPU_HZ * 10 / 9600;

#[derive(Clone, Default)]
pub(super) struct Timer {
    reload: u16,
    pub deadline: Option<u64>,
}

impl Timer {
    pub fn write(&mut self, port: u8, value: u8, now: u64) {
        match port {
            0x44 => self.reload = (self.reload & 0x3f00) | u16::from(value),
            0x45 => self.reload = (self.reload & 0xff) | (u16::from(value & 0x3f) << 8),
            0x40 => match value >> 6 {
                1 => self.deadline = None,
                3 => self.deadline = Some(now + self.period()),
                _ => {}
            },
            _ => unreachable!(),
        }
    }

    fn period(&self) -> u64 {
        u64::from(self.reload) * TIMER_CLOCK
    }

    pub fn status(&mut self, now: u64) -> u8 {
        if let Some(deadline) = self.deadline
            && now >= deadline
        {
            // Continuous mode. Reading status clears the terminal-count flag.
            let period = self.period();
            self.deadline = Some(now + period - (now - deadline) % period);
            0x40
        } else {
            0
        }
    }
}

#[derive(Clone, Default)]
struct Uart<const BYTE: u64> {
    rx: VecDeque<u8>,
    rx_at: u64,
    tx_empty: u64,
}

impl<const BYTE: u64> Uart<BYTE> {
    fn receive(&mut self, start: u64, bytes: impl IntoIterator<Item = u8>) {
        self.rx_at = start + BYTE;
        self.rx.extend(bytes);
    }

    fn ready(&self, now: u64) -> bool {
        !self.rx.is_empty() && now >= self.rx_at
    }

    fn status(&self, now: u64) -> u8 {
        // TxRDY, RxRDY, TxEMPTY. The ROM polls TxEMPTY before each OUT.
        1 | (u8::from(self.ready(now)) << 1) | (u8::from(now >= self.tx_empty) << 2)
    }

    fn read(&mut self, now: u64) -> u8 {
        if !self.ready(now) {
            return 0;
        }
        self.rx_at += BYTE;
        self.rx.pop_front().unwrap()
    }
}

#[derive(Clone, Default)]
pub(super) struct Modem {
    uart: Uart<MODEM_BYTE>,
    body: Option<Packet>,
    ack: Vec<u8>,
}

impl Modem {
    pub fn start(&mut self, packet: Packet, now: u64) {
        self.body = Some(packet);
        self.uart.receive(now, *b"01\x05"); // address, ENQ
    }

    pub fn finished(&self) -> bool {
        self.body.is_none() && self.uart.rx.is_empty()
    }

    pub fn read(&mut self, now: u64) -> u8 {
        self.uart.read(now)
    }

    pub fn status(&self, now: u64) -> u8 {
        self.uart.status(now)
    }

    pub fn write(&mut self, byte: u8, now: u64) {
        let end = now + MODEM_BYTE;
        self.uart.tx_empty = end;
        self.ack.push(byte);
        if self.ack.len() != 6 {
            return;
        }
        // The station waits for the last padding byte before changing direction.
        if let Some(Packet(body)) = self.body.take() {
            assert_eq!(self.ack, b"\x7f\x7f\x100\x7f\x7f");
            let bcc = body.iter().fold(3, |acc, b| acc ^ b);
            self.uart
                .receive(end, [2].into_iter().chain(body).chain([3, bcc]));
        } else {
            assert_eq!(self.ack, b"\x7f\x7f\x101\x7f\x7f");
            self.uart.receive(end, [4]); // EOT releases the command for execution
        }
        self.ack.clear();
    }
}

/// Transmitting still takes time with the speech unit unplugged.
#[derive(Clone, Default)]
pub(super) struct SpeechPort {
    pub connected: bool,
    uart: Uart<SPEECH_BYTE>,
    input: Vec<u8>,
    phrase: Option<Phrase>,
}

impl SpeechPort {
    pub fn read(&mut self, now: u64) -> u8 {
        self.uart.read(now)
    }

    pub fn status(&self, now: u64) -> u8 {
        self.uart.status(now)
    }

    pub fn take_phrase(&mut self, now: u64) -> Option<Phrase> {
        if now >= self.uart.tx_empty {
            self.phrase.take()
        } else {
            None
        }
    }

    pub fn write(&mut self, byte: u8, now: u64, booting: bool) {
        self.uart.tx_empty = now + SPEECH_BYTE;
        if !self.connected {
            return;
        }
        if byte != b'.' {
            self.input.push(byte);
            return;
        }
        match self.input.as_slice() {
            b"@E+" => self
                .uart
                .receive(self.uart.tx_empty, [if booting { b'\r' } else { b':' }]),
            b"@I" => self.uart.rx.clear(),
            command => {
                if let Some(p) = PHRASES.iter().find(|p| p.code.as_bytes() == command) {
                    self.phrase = Some(*p);
                }
            }
        }
        self.input.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modem_turnaround_waits_for_the_last_ack_stop_bit() {
        let mut modem = Modem::default();
        modem.start(Packet::departure(50, 2, 4, false), 0);
        let mut now = 0;
        for byte in *b"01\x05" {
            now += 51_200;
            assert_eq!(modem.status(now - 1), 5);
            assert_eq!(modem.status(now), 7);
            assert_eq!(modem.read(now), byte);
        }
        for byte in *b"\x7f\x7f\x100\x7f\x7f" {
            modem.write(byte, now);
            now += 51_200;
            assert_eq!(modem.status(now - 1) & 4, 0);
            assert_eq!(modem.status(now), 5);
        }
        assert_eq!(modem.status(now + 51_199), 5);
        assert_eq!(modem.read(now + 51_200), 2);
    }

    #[test]
    fn timer_reloads_on_terminal_count_and_clears_on_status_read() {
        let mut timer = Timer::default();
        timer.write(0x44, 205, 0);
        timer.write(0x45, 0x40, 0);
        timer.write(0x40, 0xce, 50);
        let period = 4_198_400;
        assert_eq!(timer.status(49 + period), 0);
        assert_eq!(timer.status(50 + period), 0x40);
        assert_eq!(timer.status(51 + period), 0);
        assert_eq!(timer.status(80 + 2 * period), 0x40);
        assert_eq!(timer.deadline, Some(50 + 3 * period));
        timer.write(0x40, 0x4e, 81 + 2 * period);
        assert_eq!(timer.status(50 + 3 * period), 0);
    }
}
