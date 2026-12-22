use crate::machine::{SERIAL_GAP, Serial, SerialByte};
use eframe::egui;
use std::collections::VecDeque;
use std::fmt::Write;

const MAX_ROWS: usize = 512;
const MAX_BYTES: usize = 160;

struct Row {
    direction: &'static str,
    bytes: Vec<u8>,
}

impl Row {
    fn line(&self, hex: bool) -> String {
        let mut line = format!("{:<18}", self.direction);
        if hex {
            for byte in &self.bytes {
                write!(line, " {byte:02X}").unwrap();
            }
        } else {
            write!(line, " {}", self.bytes.escape_ascii()).unwrap();
        }
        line
    }
}

#[derive(Default)]
pub struct Log {
    rows: VecDeque<Row>,
    last_cycle: u64,
}

impl Log {
    fn push(&mut self, direction: &'static str, bytes: &[u8]) {
        if self.rows.len() == MAX_ROWS {
            self.rows.pop_front();
        }
        self.rows.push_back(Row {
            direction,
            bytes: bytes.to_vec(),
        });
    }

    pub fn extend(&mut self, events: impl Iterator<Item = SerialByte>) {
        for event in events {
            let direction = match event.direction {
                Serial::ToStation => "Display → Modem",
                Serial::FromStation => "Modem → Display",
                Serial::ToSpeech => "Display → Speech",
                Serial::FromSpeech => "Speech → Display",
            };
            if let Some(row) = self.rows.back_mut()
                && row.direction == direction
                && row.bytes.len() < MAX_BYTES
                && event.cycles.wrapping_sub(self.last_cycle) < SERIAL_GAP
            {
                row.bytes.push(event.byte);
            } else {
                self.push(direction, &[event.byte]);
            }
            self.last_cycle = event.cycles;
        }
    }

    pub fn direct(&mut self, command: &[u8], reply: &[u8]) {
        for bytes in command.chunks(MAX_BYTES) {
            self.push("Host → Speech", bytes);
        }
        for bytes in reply.chunks(MAX_BYTES) {
            self.push("Speech → Host", bytes);
        }
    }
}

#[derive(Default)]
pub struct Monitor {
    open: bool,
    hex: bool,
}

const TITLE: &str = "Serial output";

impl Monitor {
    pub fn open(&mut self, ctx: &egui::Context) {
        if self.open && !ctx.embed_viewports() {
            let id = egui::ViewportId::from_hash_of(TITLE);
            ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
        }
        self.open = true;
    }

    pub fn show(&mut self, ctx: &egui::Context, log: &mut Log) {
        if !self.open {
            return;
        }
        let size = [760., 360.];
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(TITLE),
            egui::ViewportBuilder::default()
                .with_title(TITLE)
                .with_inner_size(size),
            |ctx, class| {
                if class == egui::ViewportClass::Embedded {
                    egui::Window::new(TITLE)
                        .open(&mut self.open)
                        .default_size(size)
                        .show(ctx, |ui| contents(ui, log, &mut self.hex));
                } else {
                    egui::CentralPanel::default().show(ctx, |ui| contents(ui, log, &mut self.hex));
                    if ctx.input(|i| {
                        i.viewport().close_requested() || i.key_pressed(egui::Key::Escape)
                    }) {
                        self.open = false;
                    }
                }
            },
        );
    }
}

fn contents(ui: &mut egui::Ui, log: &mut Log, hex: &mut bool) {
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(hex, false, "Text");
        ui.selectable_value(hex, true, "Hex");
        ui.separator();
        if ui
            .add_enabled(
                crate::controls::clipboard_available(),
                egui::Button::new("Copy all"),
            )
            .on_disabled_hover_text("Copying requires HTTPS or localhost")
            .clicked()
        {
            let mut text = String::new();
            for row in &log.rows {
                writeln!(text, "{}", row.line(*hex)).unwrap();
            }
            ui.ctx().copy_text(text);
        }
        if ui.button("Clear").clicked() {
            log.rows.clear();
        }
    });
    ui.separator();
    if log.rows.is_empty() {
        ui.weak("Waiting for serial traffic. Try Boot or Wait for modem in Display.");
        return;
    }
    let height = ui.text_style_height(&egui::TextStyle::Monospace);
    egui::ScrollArea::both()
        .auto_shrink(false)
        .stick_to_bottom(true)
        .show_rows(ui, height, log.rows.len(), |ui, range| {
            for index in range {
                let line = egui::RichText::new(log.rows[index].line(*hex)).monospace();
                ui.add(egui::Label::new(line).extend());
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        machine::{Machine, Packet},
        service::{Content, Platform},
        speech::PHRASES,
    };

    #[test]
    fn boot_replays_the_handshake_once_at_the_original_time() {
        let mut platform = Platform::new(Default::default());
        platform.advance(7.);
        assert!(platform.serial.rows.is_empty());
        for _ in 0..500 {
            platform.advance(0.001);
        }
        let rows = &platform.serial.rows;
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].bytes, b"@I.@E-.");
        assert_eq!(rows[1].bytes, b"@E+.");
        assert_eq!(rows[2].direction, "Speech → Display");
        assert_eq!(rows[2].bytes, b"\r");
        assert_eq!(rows[3].bytes, b"@E-.");
        platform.advance(5.);
        assert_eq!(platform.serial.rows[4].direction, "Modem → Display");
        assert_eq!(platform.serial.rows.len(), 9);
    }

    #[test]
    fn station_packet_reaches_the_speech_unit_without_replaying_boot() {
        let mut platform = Platform::new(Default::default());
        platform
            .direct()
            .transmit(Packet::parse("0200400E02062323MM30").unwrap());
        platform.advance(3.);
        let rows = &platform.serial.rows;
        assert_eq!(rows[0].bytes, b"01\x05");
        assert_eq!(rows[1].direction, "Display → Modem");
        assert_eq!(rows[5].direction, "Display → Speech");
        assert_eq!(rows[5].bytes, b"@E+.");
        assert!(rows[6].line(false).ends_with(r".\r\n:"));
        assert!(rows[6].line(true).ends_with("2E 0D 0A 3A"));
        assert_eq!(rows[7].bytes, b".MM.");
    }

    fn departure(number: u8, auto: bool) -> Platform {
        let mut platform = Platform::new(Default::default());
        let index = platform
            .bank
            .iter()
            .position(|m| m.number == number)
            .unwrap();
        let service = platform.schedule.edit();
        service.content = Content::Stored(index);
        service.apply_message_display_defaults(number);
        service.blink = false;
        platform.schedule.announce = auto;
        platform.restart();
        platform
    }

    #[test]
    fn loop_sends_the_phrase_in_the_departure_and_plays_the_rom_output() {
        for phrase in PHRASES {
            let mut platform = departure(phrase.message, true);
            let mut station = Machine::boot();
            let number = phrase.message;
            let fields = if number == 3 { "0000" } else { "0206" };
            let packet = format!("0200400E{fields}{number:02}{number:02}{}30", phrase.code);
            station.send(Packet::parse(&packet).unwrap());
            let expected = station.advance(0.).unwrap();
            let mut reference = Log::default();
            reference.extend(station.drain_serial());

            assert_eq!(platform.advance(0.5), None);
            let recording = platform.advance(3.).unwrap();
            assert_eq!(recording.code, phrase.code);
            assert_eq!(recording.pcm, expected.pcm);
            assert_eq!(platform.serial.rows.len(), reference.rows.len());
            for (row, expected) in platform.serial.rows.iter().zip(reference.rows) {
                assert_eq!(row.direction, expected.direction);
                assert_eq!(row.bytes, expected.bytes);
            }
        }
    }

    #[test]
    fn auto_announce_repeats_from_the_rom_timer_without_resending_the_departure() {
        let mut platform = departure(23, true);
        assert_eq!(platform.advance(3.).unwrap().code, "MM");
        assert!(
            platform.serial.rows[2]
                .line(false)
                .contains("0200400E02062323MM30")
        );
        platform.serial.rows.clear();
        for _ in 0..4 {
            assert_eq!(platform.advance(29.), None);
            assert_eq!(platform.advance(1.).unwrap().code, "MM");
        }
        assert_eq!(platform.serial.rows.len(), 4);
        for row in &platform.serial.rows {
            assert_eq!(row.direction, "Display → Speech");
            assert_eq!(row.bytes, b".MM.");
        }
        assert_eq!(platform.advance(2.), None);
        assert!(platform.serial.rows[6].line(false).contains("0200400S"));
    }

    #[test]
    fn changing_auto_announce_updates_the_running_sign_without_restarting_the_loop() {
        let mut platform = departure(23, false);
        assert_eq!(platform.advance(10.), None);
        platform.schedule.announce = true;
        platform.send_departure();
        assert_eq!(platform.advance(3.).unwrap().code, "MM");
        platform.schedule.paused = true;
        assert_eq!(platform.advance(40.), None);
        assert_eq!(platform.remaining, 137.);
        platform.schedule.paused = false;
        assert_eq!(platform.advance(30.).unwrap().code, "MM");
        platform.schedule.announce = false;
        platform.send_departure();
        assert_eq!(platform.advance(35.), None);
        assert_eq!(platform.remaining, 72.);
    }

    #[test]
    fn blink_change_keeps_the_announcement_on_the_current_departure() {
        let mut platform = departure(23, true);
        platform.schedule.edit().blink = true;
        assert_eq!(platform.advance(3.).unwrap().code, "MM");
        for _ in 0..3 {
            assert_eq!(platform.advance(30.).unwrap().code, "MM");
        }
        assert!(
            platform
                .serial
                .rows
                .iter()
                .any(|row| row.line(false).contains("0200400E00162323MM30"))
        );
        assert_eq!(platform.advance(30.).unwrap().code, "MM");
    }

    #[test]
    fn manual_announce_sends_a_second_silent_departure_to_stop_repeats() {
        let mut platform = departure(23, false);
        assert_eq!(platform.advance(4.), None);
        platform.serial.rows.clear();
        platform.announce(PHRASES[3]);
        assert_eq!(platform.advance(1.), None);
        assert_eq!(platform.advance(2.).unwrap().code, "MM");
        assert_eq!(platform.advance(3.), None);
        assert!(
            platform.serial.rows[2]
                .line(false)
                .contains("0200400E02062323MM30")
        );
        assert!(
            platform.serial.rows[10]
                .line(false)
                .contains("0200400E020623230000")
        );
        assert_eq!(platform.advance(31.), None);
    }

    #[test]
    fn direct_speech_history_keeps_the_latest_rows_and_bounds_long_replies() {
        let mut log = Log::default();
        for _ in 0..MAX_ROWS {
            log.direct(b"@E+.", b"\r\n:");
        }
        log.direct(b"@A-.A", &[b'A'; MAX_BYTES + 1]);
        assert_eq!(log.rows.len(), MAX_ROWS);
        assert_eq!(log.rows[MAX_ROWS - 3].bytes, b"@A-.A");
        assert_eq!(log.rows[MAX_ROWS - 2].bytes.len(), MAX_BYTES);
        assert_eq!(log.rows.back().unwrap().bytes, b"A");
    }
}
