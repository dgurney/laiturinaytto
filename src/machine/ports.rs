//! Timing of the 8155 and the two 8251s in the modes selected by the ROM.
use super::{CPU_HZ, Packet, TIMER_HZ};
use crate::speech::{RATE, Recording, gsp::Gsp};
use std::collections::VecDeque;

const TIMER_CLOCK: u64 = CPU_HZ / TIMER_HZ;
// Both 7E1 and 8N1 take ten bit times per character.
const MODEM_BYTE: u64 = CPU_HZ * 10 / 600;
pub(super) const SPEECH_BYTE: u64 = CPU_HZ * 10 / 9600;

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
    rx: VecDeque<(u64, u8)>,
    tx_empty: u64,
}

impl<const BYTE: u64> Uart<BYTE> {
    fn receive(&mut self, start: u64, bytes: impl IntoIterator<Item = u8>) {
        let mut end = self.rx.back().map_or(start, |&(at, _)| at.max(start));
        for byte in bytes {
            end += BYTE;
            self.rx.push_back((end, byte));
        }
    }

    fn ready(&self, now: u64) -> bool {
        self.rx.front().is_some_and(|&(at, _)| at <= now)
    }

    fn status(&self, now: u64) -> u8 {
        // TxRDY, RxRDY, TxEMPTY. The ROM polls TxEMPTY before each OUT.
        1 | (u8::from(self.ready(now)) << 1) | (u8::from(now >= self.tx_empty) << 2)
    }

    fn read(&mut self, now: u64) -> Option<u8> {
        if !self.ready(now) {
            return None;
        }
        // The 8251 only retains the last completed byte on overrun.
        while self.rx.get(1).is_some_and(|&(at, _)| at <= now) {
            self.rx.pop_front();
        }
        self.rx.pop_front().map(|(_, byte)| byte)
    }
}

pub(crate) const ACK0: &[u8] = &[0x7f, 0x7f, 0x10, b'0', 0x7f, 0x7f];
pub(crate) const ACK1: &[u8] = &[0x7f, 0x7f, 0x10, b'1', 0x7f, 0x7f];
pub(crate) const NAK: &[u8] = &[0x7f, 0x7f, 0x15, 0x7f, 0x7f];
const EOT: u8 = 4;

#[derive(Clone, Default)]
enum Transfer {
    #[default]
    Idle,
    Enquiry(Packet),
    Writing(Vec<u8>),
}

#[derive(Clone, Default)]
pub(super) struct Modem {
    uart: Uart<MODEM_BYTE>,
    transfer: Transfer,
    ack_deadline: Option<u64>,
    response: Vec<u8>,
    pub replies: VecDeque<Result<Vec<u8>, &'static str>>,
}

impl Modem {
    #[cfg(test)]
    pub fn diagnostic(&self) -> String {
        format!(
            "transfer={} rx={} response={:02x?} deadline={:?}",
            match &self.transfer {
                Transfer::Idle => "idle".into(),
                Transfer::Enquiry(_) => "enquiry".into(),
                Transfer::Writing(b) => format!("writing {}", b.len()),
            },
            self.uart.rx.len(),
            self.response,
            self.ack_deadline
        )
    }

    pub fn start(&mut self, packet: Packet, now: u64) {
        let address = match packet {
            Packet::Write(_) => *b"01",
            Packet::Read => *b"00",
        };
        // Retry at a different phase of the 8155. The longest frame fits
        // inside two periods, but the first count can come just after STX.
        self.ack_deadline =
            matches!(packet, Packet::Write(_)).then_some(now + 7 * 205 * TIMER_CLOCK / 3);
        self.transfer = Transfer::Enquiry(packet);
        self.response.clear();
        self.uart.receive(now, [address[0], address[1], 5]); // ENQ
    }

    fn end_write(&mut self) {
        if matches!(self.transfer, Transfer::Writing(_)) {
            self.transfer = Transfer::Idle;
            self.ack_deadline = None;
        }
    }

    pub fn finished(&mut self, now: u64) -> bool {
        if !self.uart.rx.is_empty() {
            // An embedded EOT can return the ROM to address polling mid-frame.
            // Let the rest of the bytes arrive without repeating the write.
            self.end_write();
            return false;
        }
        let retry = match std::mem::take(&mut self.transfer) {
            Transfer::Idle => return true,
            // A redraw can drain the ENQ via IN 10 at 413Dh.
            Transfer::Enquiry(packet) => packet,
            // Oversized writes cannot succeed at any timer phase.
            Transfer::Writing(body) if body.len() > 126 => {
                self.ack_deadline = None;
                return true;
            }
            // The ROM timed out before ACK 1.
            Transfer::Writing(body) => Packet::Write(body),
        };
        self.start(retry, now);
        false
    }

    pub fn read(&mut self, now: u64) -> Option<u8> {
        self.uart.read(now).map(|byte| byte & 0x7f)
    }

    pub fn status(&mut self, now: u64) -> u8 {
        if self.ack_deadline.is_some_and(|at| now >= at) {
            // After two terminal counts the ROM abandons a long frame and
            // waits for a new STX. Cancel with EOT before retrying.
            self.ack_deadline = None;
            // An oversized frame cannot fit the ROM's 128-byte STX/ETX buffer.
            // Deliver its remaining bytes, then cancel without retrying forever.
            if matches!(&self.transfer, Transfer::Writing(body) if body.len() > 126) {
                self.end_write();
            }
            self.uart.receive(now, [EOT]);
        }
        self.uart.status(now)
    }

    pub fn write(&mut self, byte: u8, now: u64) {
        let end = now + MODEM_BYTE;
        self.uart.tx_empty = end;
        self.response.push(byte & 0x7f);
        match (&mut self.transfer, self.response.as_slice()) {
            (Transfer::Enquiry(Packet::Write(body)), ACK0) => {
                let bcc = checksum(body);
                self.uart.receive(
                    end,
                    [2].into_iter().chain(body.iter().copied()).chain([3, bcc]),
                );
                self.transfer = Transfer::Writing(std::mem::take(body));
            }
            (_, ACK0 | ACK1 | NAK) => {
                // EOT completes ACK 1 or cancels the wait for STX after
                // a rejected frame or an unsolicited ACK 0.
                self.end_write();
                self.uart.receive(end, [EOT]);
            }
            _ => return,
        }
        self.response.clear();
    }

    /// The ROM has finished shifting its reply and is waiting for DLE 1.
    pub fn acknowledge(&mut self) {
        if !matches!(self.transfer, Transfer::Enquiry(Packet::Read)) {
            // A stray read enquiry must not supply the next caller's reply.
            self.end_write();
            self.uart.receive(self.uart.tx_empty, [EOT]);
            self.response.clear();
            return;
        }
        self.transfer = Transfer::Idle;
        let reply = match self.response.as_slice() {
            [0x7f, 0x7f, 2, body @ .., 3, bcc, 0x7f, 0x7f] if checksum(body) == *bcc => {
                self.uart.receive(self.uart.tx_empty, [0x10, b'1']);
                Ok(body.to_vec())
            }
            _ => {
                // In particular, the sender treats a BCC of 17h as an end marker.
                self.uart.receive(self.uart.tx_empty, [EOT]);
                Err("Incomplete or corrupt modem reply")
            }
        };
        self.replies.push_back(reply);
    }
}

pub(crate) fn checksum(body: &[u8]) -> u8 {
    body.iter().fold(3, |acc, b| acc ^ b) // Include ETX, exclude STX.
}

/// Transmitting still takes time with the speech unit unplugged.
#[derive(Clone, Default)]
pub(super) struct SpeechPort {
    uart: Uart<SPEECH_BYTE>,
    unit: Option<Gsp>,
    playing_until: u64,
    recording: Option<Recording>,
    #[cfg(test)]
    pub faults: usize,
}

impl SpeechPort {
    pub fn new(connected: bool) -> Self {
        Self {
            unit: connected.then(Gsp::default),
            ..Default::default()
        }
    }

    pub fn read(&mut self, now: u64) -> Option<u8> {
        self.uart.read(now)
    }

    pub fn status(&self, now: u64) -> u8 {
        self.uart.status(now)
    }

    pub fn take_recording(&mut self, now: u64) -> Option<Recording> {
        if now >= self.uart.tx_empty {
            self.recording.take()
        } else {
            None
        }
    }

    pub fn write(&mut self, byte: u8, now: u64) -> Option<&Recording> {
        let end = now + SPEECH_BYTE;
        self.uart.tx_empty = end;
        let unit = self.unit.as_mut()?;
        // F890 disables the serial interrupt during playback.
        if end < self.playing_until {
            return None;
        }
        let result = unit.send(&[byte]);
        #[cfg(test)]
        if result.is_err() {
            self.faults += 1;
        }
        let mut output = result.ok()?;
        self.uart.receive(end, std::mem::take(&mut output.serial));
        let recording = output.recording()?;
        self.playing_until = end + recording.pcm.len() as u64 * CPU_HZ / u64::from(RATE);
        Some(self.recording.insert(recording))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_oversized_write_is_not_retried_after_return_to_address_polling() {
        let mut modem = Modem {
            transfer: Transfer::Writing(vec![b'X'; 139]),
            ack_deadline: Some(100),
            ..Default::default()
        };
        assert!(modem.finished(50));
        assert!(modem.uart.rx.is_empty());
        assert!(modem.ack_deadline.is_none());
    }

    #[test]
    fn modem_turnaround_waits_for_the_last_ack_stop_bit() {
        let mut modem = Modem::default();
        modem.start(Packet::departure(50, 2, 4, false), 0);
        let mut now = 0;
        for byte in *b"01\x05" {
            now += 51_200;
            assert_eq!(modem.status(now - 1), 5);
            assert_eq!(modem.status(now), 7);
            assert_eq!(modem.read(now), Some(byte));
        }
        for byte in *b"\x7f\x7f\x100\x7f\x7f" {
            modem.write(byte, now);
            now += 51_200;
            assert_eq!(modem.status(now - 1) & 4, 0);
            assert_eq!(modem.status(now), 5);
        }
        assert_eq!(modem.status(now + 51_199), 5);
        assert_eq!(modem.read(now + 51_200), Some(2));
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
