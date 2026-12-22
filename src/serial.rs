mod modem;

use crate::{
    controls,
    machine::{Packet, SERIAL_GAP, Serial, SerialByte},
    service::Platform,
    speech::gsp::Input,
};
use eframe::egui;
use std::collections::VecDeque;
use std::fmt::Write;

const MAX_ROWS: usize = 512;
const MAX_BYTES: usize = 160;

struct Row {
    label: &'static str,
    bytes: Vec<u8>,
}

impl Row {
    fn line(&self, hex: bool) -> String {
        if self.bytes.is_empty() {
            return self.label.to_owned();
        }
        let mut line = format!("{:<18}", self.label);
        if hex {
            for byte in &self.bytes {
                write!(line, " {byte:02X}").unwrap();
            }
        } else {
            write!(line, " {}", self.bytes.escape_ascii()).unwrap();
            if self.label == "Modem reply"
                && let Some(summary) = modem::describe_reply(&self.bytes)
            {
                write!(line, "   {summary}").unwrap();
            }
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
    fn push(&mut self, label: &'static str, bytes: &[u8]) {
        if self.rows.len() == MAX_ROWS {
            self.rows.pop_front();
        }
        self.rows.push_back(Row {
            label,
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
                && row.label == direction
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

    pub fn error(&mut self, message: &'static str) {
        self.push(message, &[]);
    }

    pub fn reply(&mut self, reply: &Result<Vec<u8>, &'static str>) {
        match reply {
            Ok(bytes) => self.push("Modem reply", bytes),
            Err(error) => self.error(error),
        }
    }

    pub fn ignored(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.push("Ignored (busy)", bytes);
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

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SpeechStatus {
    Ready,
    Directory,
    Busy(web_time::Duration),
}

pub enum Request {
    Modem(Packet),
    Query(Packet),
    Speech(Input),
}

#[derive(Default, PartialEq, Clone, Copy, Hash)]
enum Port {
    #[default]
    Modem,
    Speech,
}

impl Port {
    fn parse(self, text: &str) -> Result<Request, String> {
        match self {
            Self::Modem => Packet::parse(text).map(Request::Modem),
            Self::Speech => Input::serial(text).map(Request::Speech),
        }
    }

    fn examples(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Modem => &[
                ("Write upper row", "12000blTHELSINKI"),
                ("The disappearing /- marker", "120000lTTEST/-ING"),
                ("Count down from 0:AB to 0:11", "0200400EAB0600000000"),
                ("Clear display", "0200400N"),
                ("Departure with speech", "0200400E02062323MM30"),
                ("Select status for Read", "0200400S"),
                ("Select last departure for Read", "0200400L"),
            ],
            Self::Speech => &[
                ("Play two phrases", "RL KP."),
                ("Use / between three stops", "@S/.RL/KP/IK."),
                ("Replay", "@R."),
                ("Enable echo", "@E+."),
                ("Open recording directory", "@E+.@A-.A"),
                ("Reset speech unit", "@I."),
            ],
        }
    }

    fn examples_menu(self, ui: &mut egui::Ui) -> Option<String> {
        let area = ui.ctx().content_rect();
        ui.set_width((area.width() - 32.).min(404.));
        egui::ScrollArea::vertical()
            .max_height(area.height() - 64.)
            .show(ui, |ui| {
                // egui remembers the popup height, so lay out every row even on a click.
                let mut selected = None;
                for &(name, command) in self.examples() {
                    let button = egui::Button::new(format!("{name}    {command}")).truncate();
                    if ui.add(button).clicked() {
                        selected = Some(command.to_owned());
                    }
                }
                if self == Self::Speech {
                    ui.separator();
                    for (count, label) in [
                        (20, "20 × IK · Fill the speech queue"),
                        (21, "21 × IK · ROM bug resets the speech unit"),
                    ] {
                        if ui.button(label).clicked() {
                            selected = Some(ik_queue(count));
                        }
                    }
                }
                selected
            })
            .inner
    }
}

fn ik_queue(count: usize) -> String {
    format!("{}IK.", "IK ".repeat(count - 1))
}

#[derive(Default)]
struct Console {
    port: Port,
    modem: String,
    composer: modem::Composer,
    speech: String,
    error: String,
}

impl Console {
    fn show(
        &mut self,
        ui: &mut egui::Ui,
        speech: SpeechStatus,
        platform: &mut Platform,
    ) -> Option<Request> {
        let mut query = None;
        let mut focus = false;
        ui.horizontal_wrapped(|ui| {
            for (port, label) in [(Port::Modem, "Modem"), (Port::Speech, "Speech")] {
                if ui.selectable_value(&mut self.port, port, label).clicked() {
                    self.error.clear();
                    focus = true;
                }
            }
            ui.separator();
            if self.port == Port::Speech && speech == SpeechStatus::Directory {
                ui.strong("Directory mode");
                ui.label("Click Send Esc to return to speech commands.");
                return;
            }
            ui.menu_button("Examples", |ui| {
                if let Some(command) = self.port.examples_menu(ui) {
                    if self.port == Port::Modem {
                        self.composer.command = modem::Command::Raw;
                    }
                    *self.draft() = command;
                    self.error.clear();
                    focus = true;
                    ui.close();
                }
            });
            if self.port == Port::Modem {
                for (name, body) in modem::QUERIES {
                    if ui
                        .button(name)
                        .on_hover_text(format!("Send {body}, then Read"))
                        .clicked()
                    {
                        query = Some(Request::Query(Packet::parse(body).unwrap()));
                    }
                }
            }
            if self.port == Port::Speech
                && let SpeechStatus::Busy(remaining) = speech
            {
                ui.label(format!(
                    "Speaking · {} s left · Input ignored",
                    remaining.as_secs_f64().ceil()
                ));
            }
        });
        if self.port == Port::Modem {
            let previous = self.composer.command;
            self.composer.select_command(ui);
            if previous != self.composer.command {
                self.error.clear();
                focus = true;
            }
            if self.composer.command != modem::Command::Raw {
                let request = self
                    .composer
                    .show(ui, platform.modem_sign(), &mut self.modem, focus);
                if request.is_some() {
                    platform.rear = false;
                }
                return query.or(request);
            }
        }
        let port = self.port;
        let (hint, action, help) = match port {
            Port::Modem => (
                "Packet body, e.g. 12000blTHELSINKI",
                "Read",
                "Read the controller’s reply. Send 0200400S first for status or 0200400L for the last departure.",
            ),
            Port::Speech => (
                if speech == SpeechStatus::Directory {
                    "A lists all · K starts at KP · + sound on · - sound off"
                } else {
                    "ASCII, e.g. RL KP. or @E+."
                },
                "Send Esc",
                "Send the Escape byte to leave the speech directory.",
            ),
        };
        let request = ui
            .horizontal(|ui| {
                let width = ui.available_width() - 152.;
                let input = ui.add(
                    egui::TextEdit::singleline(self.draft())
                        .id_salt(("serial", port))
                        .font(egui::TextStyle::Monospace)
                        .hint_text(egui::RichText::new(hint).weak())
                        .desired_width(width),
                );
                if input.changed() {
                    self.error.clear();
                }
                let enter = input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let ready = !self.draft().is_empty();
                let send = ui.add_enabled(ready, controls::primary("Send")).clicked();
                let special = ui
                    .add_sized(
                        [78., ui.spacing().interact_size.y],
                        egui::Button::new(action),
                    )
                    .on_hover_text(help)
                    .clicked();
                if focus || enter || send || special {
                    input.request_focus();
                }
                if special {
                    return Some(match port {
                        Port::Modem => Request::Modem(Packet::Read),
                        Port::Speech => Request::Speech(Input::Serial(vec![0x1b])),
                    });
                }
                if send || (enter && ready) {
                    return self.submit();
                }
                None
            })
            .inner;
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        query.or(request)
    }

    fn submit(&mut self) -> Option<Request> {
        match self.port.parse(self.draft()) {
            Ok(request) => {
                self.draft().clear();
                self.error.clear();
                Some(request)
            }
            Err(error) => {
                self.error = error;
                None
            }
        }
    }

    fn draft(&mut self) -> &mut String {
        match self.port {
            Port::Modem => &mut self.modem,
            Port::Speech => &mut self.speech,
        }
    }
}

#[derive(Default)]
pub struct Monitor {
    open: bool,
    hex: bool,
    console: Console,
}

const TITLE: &str = "Serial console";

impl Monitor {
    pub fn open(&mut self, ctx: &egui::Context) {
        if self.open && !ctx.embed_viewports() {
            let id = egui::ViewportId::from_hash_of(TITLE);
            ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
        }
        self.open = true;
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        platform: &mut Platform,
        speech: SpeechStatus,
    ) -> Option<Request> {
        if !self.open {
            return None;
        }
        let size = [760., 420.];
        let min_size = [300., 260.];
        let mut request = None;
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(TITLE),
            egui::ViewportBuilder::default()
                .with_title(TITLE)
                .with_min_inner_size(min_size)
                .with_inner_size(size),
            |ctx, class| {
                let mut contents = |ui: &mut egui::Ui| {
                    let input_height = (ui.available_height() - 112.).max(96.);
                    request = egui::TopBottomPanel::bottom("serial_input")
                        .show_separator_line(false)
                        .frame(egui::Frame::NONE)
                        .show_inside(ui, |ui| {
                            ui.separator();
                            egui::ScrollArea::vertical()
                                .id_salt("command_fields")
                                .min_scrolled_height(input_height)
                                .max_height(input_height)
                                .show(ui, |ui| self.console.show(ui, speech, platform))
                                .inner
                        })
                        .inner;
                    toolbar(ui, &mut platform.serial, &mut self.hex);
                    ui.separator();
                    traffic(ui, &platform.serial, self.hex);
                };
                if class == egui::ViewportClass::Embedded {
                    egui::Window::new(TITLE)
                        .open(&mut self.open)
                        .min_size(min_size)
                        .default_size(size)
                        .show(ctx, contents);
                } else {
                    egui::CentralPanel::default().show(ctx, &mut contents);
                    if ctx.input(|i| {
                        i.viewport().close_requested() || i.key_pressed(egui::Key::Escape)
                    }) {
                        self.open = false;
                    }
                }
            },
        );
        request
    }
}

fn toolbar(ui: &mut egui::Ui, log: &mut Log, hex: &mut bool) {
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(hex, false, "Text");
        ui.selectable_value(hex, true, "Hex");
        ui.separator();
        if ui
            .add_enabled(
                controls::clipboard_available(),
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
}

fn traffic(ui: &mut egui::Ui, log: &Log, hex: bool) {
    if log.rows.is_empty() {
        ui.weak("Waiting for serial traffic. Choose an example or send a command below.");
        return;
    }
    let height = ui.text_style_height(&egui::TextStyle::Monospace);
    egui::ScrollArea::both()
        .auto_shrink(false)
        .stick_to_bottom(true)
        .show_rows(ui, height, log.rows.len(), |ui, range| {
            for index in range {
                let row = &log.rows[index];
                let mut line = egui::RichText::new(row.line(hex)).monospace();
                if row.bytes.is_empty() {
                    line = line.color(ui.visuals().error_fg_color);
                }
                ui.add(egui::Label::new(line).extend());
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        App,
        machine::{Machine, Packet},
        service::{Content, Platform},
        speech::PHRASES,
    };

    #[test]
    fn choosing_the_first_example_keeps_the_full_menu_height() {
        for port in [Port::Modem, Port::Speech] {
            let ctx = egui::Context::default();
            let frame = |events| {
                let mut result = None;
                let input = egui::RawInput {
                    events,
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let menu = ui.scope(|ui| port.examples_menu(ui));
                        result = Some((menu.response.rect, menu.inner));
                    });
                });
                result.unwrap()
            };
            let (menu, _) = frame(vec![]);
            let pos = menu.min + egui::vec2(8., 8.);
            let click = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(vec![egui::Event::PointerMoved(pos), click(true)]);
            let (selected, command) = frame(vec![click(false)]);
            assert_eq!(command.as_deref(), Some(port.examples()[0].1));
            assert_eq!(selected.height(), menu.height());
        }
    }

    #[test]
    fn embedded_console_sends_a_timed_packet_and_keeps_invalid_input() {
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(true);
        controls::style(&ctx);
        let mut app = App::new(Default::default(), false);
        app.monitor.open(&ctx);
        app.monitor.console.composer.command = modem::Command::Raw;
        let frame = |app: &mut App, events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(390., 360.),
                )),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                let speech = app.speech_status();
                if let Some(request) = app.monitor.show(ctx, &mut app.platform, speech) {
                    app.send_serial(request);
                }
            })
        };
        for _ in 0..3 {
            frame(&mut app, vec![]);
        }
        let output = frame(&mut app, vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text().starts_with("Packet body") => {
                    Some(text.pos + egui::vec2(4., 4.))
                }
                _ => None,
            })
            .unwrap();
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(&mut app, vec![egui::Event::PointerMoved(pos), click(true)]);
        frame(&mut app, vec![click(false)]);
        let enter = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        frame(
            &mut app,
            vec![egui::Event::Text("12000bl".into()), enter.clone()],
        );
        assert_eq!(app.monitor.console.modem, "12000bl");
        assert!(!app.monitor.console.error.is_empty());
        assert!(matches!(app.platform.mode, crate::service::Mode::Boot(_)));

        frame(
            &mut app,
            vec![egui::Event::Text("THELSINKI ".into()), enter],
        );
        assert!(app.monitor.console.modem.is_empty());
        assert!(app.monitor.console.error.is_empty());
        assert_eq!(app.platform.frame(), crate::machine::Display::default());
        app.send_serial(Request::Modem(Packet::Read));
        app.platform.advance(4.);
        assert_ne!(app.platform.frame(), crate::machine::Display::default());
        assert_eq!(
            app.platform.take_reply(),
            Some(Ok(b"12000blLHELSINKI ".to_vec()))
        );
        assert_eq!(
            app.platform
                .serial
                .rows
                .iter()
                .filter(|row| row.bytes == b"01\x05")
                .count(),
            1
        );
    }

    #[test]
    fn direct_speech_ignores_input_until_the_last_sample() {
        let mut app = App::new(Default::default(), false);
        let before = web_time::Instant::now();
        let first = app.speech_output(Input::serial("RL KP.").unwrap()).unwrap();
        let duration = web_time::Duration::from_secs_f64(79532. / 8000.);
        assert_eq!(first.samples.len(), 79532);
        let end = app.speech_busy_until;
        assert!(end >= before + duration && end <= web_time::Instant::now() + duration);
        assert!(matches!(app.speech_status(), SpeechStatus::Busy(_)));

        for text in [ik_queue(21).as_str(), "@I.", "@E+.@A-.A", "\x1b"] {
            app.send_serial(Port::Speech.parse(text).unwrap());
            let row = app.platform.serial.rows.back().unwrap();
            assert_eq!(row.label, "Ignored (busy)");
            assert_eq!(row.bytes, text.as_bytes());
            assert_eq!(app.speech_busy_until, end);
        }
        app.speech_busy_until = web_time::Instant::now();
        assert_eq!(app.speech_status(), SpeechStatus::Ready);
        let replay = app.speech_output(Input::serial("@R.").unwrap()).unwrap();
        assert_eq!(replay.samples, first.samples);
    }

    #[test]
    fn live_serial_drops_the_rest_of_a_burst_and_stop_releases_the_unit() {
        let mut app = App::new(Default::default(), false);
        let output = app
            .speech_output(Input::serial("@E+.RL.KP.").unwrap())
            .unwrap();
        assert_eq!(output.phrases, [(PHRASES[0], 7)]);
        let rows = &app.platform.serial.rows;
        assert_eq!(rows[0].bytes, b"@E+.RL.");
        assert_eq!(rows[1].bytes, b"\r\n:RL.");
        assert_eq!(rows[2].label, "Ignored (busy)");
        assert_eq!(rows[2].bytes, b"KP.");
        app.stop_audio();
        assert_eq!(app.speech_status(), SpeechStatus::Ready);
        let next = app.speech_output(Input::serial("KP.").unwrap()).unwrap();
        assert_eq!(next.phrases, [(PHRASES[1], 7)]);
    }

    #[test]
    fn speech_queue_examples_show_the_limit_and_recover_after_reset() {
        let mut app = App::new(Default::default(), false);
        let full = Input::serial(&ik_queue(20)).unwrap();
        assert_eq!(
            app.speech_output(full).unwrap().phrases,
            [(PHRASES[2], 7); 20]
        );

        app.stop_audio();
        let command = ik_queue(21);
        assert_eq!(command.split_whitespace().count(), 21);
        app.send_serial(Port::Speech.parse(&command).unwrap());
        let rows = &app.platform.serial.rows;
        assert_eq!(rows[rows.len() - 2].bytes, command.as_bytes());
        assert!(
            rows.back()
                .unwrap()
                .line(false)
                .contains("speech unit was reset")
        );
        let next = app.speech_output(Input::serial("IK.").unwrap()).unwrap();
        assert_eq!(next.phrases, [(PHRASES[2], 7)]);
    }

    #[test]
    fn directory_prompt_treats_phrase_codes_as_keys_until_escape() {
        let mut app = App::new(Default::default(), false);
        let send = |app: &mut App, text| app.speech_output(Input::serial(text).unwrap()).unwrap();
        send(&mut app, "@S/.RL/KP/IK.");
        app.stop_audio();
        assert!(!app.gsp.in_directory());
        send(&mut app, "@E+.@A-.A");
        assert!(app.gsp.in_directory());
        let reply = send(&mut app, "RL KP.");
        assert!(reply.samples.is_empty());
        assert!(reply.serial.ends_with(b">"));
        assert!(app.gsp.in_directory());
        send(&mut app, "\x1b");
        assert!(!app.gsp.in_directory());
        let reply = send(&mut app, "RL KP.");
        assert_eq!(reply.recording().unwrap().code, "RL KP");
    }

    #[test]
    fn speech_directory_is_interactive_without_switching_the_display() {
        let mut app = App::new(Default::default(), false);
        app.platform.restart();
        for input in ["@E+.@A-.", "K", "\x1b"] {
            app.send_serial(Port::Speech.parse(input).unwrap());
        }
        assert!(app.platform.mode == crate::service::Mode::Service);
        let rows = &app.platform.serial.rows;
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[2].bytes, b"K");
        assert!(rows[3].bytes.starts_with(b"KP.\r\nMM."));
        assert_eq!(rows[4].bytes, [27]);
        assert_eq!(rows[5].bytes, b"\r \r:");
        assert!(Port::Speech.parse("Ä").is_err());
        assert!(Port::Speech.parse(&"X".repeat(129)).is_err());
    }

    #[test]
    fn modem_errors_are_legible_in_hex_and_the_next_read_recovers() {
        let mut platform = Platform::new(Default::default());
        for body in ["12000blTe", "0200400S"] {
            platform.direct().transmit(Packet::parse(body).unwrap());
            platform.direct().transmit(Packet::Read);
        }
        platform.advance(5.);
        while let Some(reply) = platform.take_reply() {
            platform.serial.reply(&reply);
        }
        let rows = platform.serial.rows;
        assert_eq!(
            rows[rows.len() - 2].line(true),
            "Incomplete or corrupt modem reply"
        );
        assert_eq!(rows.back().unwrap().label, "Modem reply");
        assert_eq!(rows.back().unwrap().bytes, b"02004OO");
    }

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
        assert_eq!(rows[2].label, "Speech → Display");
        assert_eq!(rows[2].bytes, b"\r");
        assert_eq!(rows[3].bytes, b"@E-.");
        platform.advance(5.);
        assert_eq!(platform.serial.rows[4].label, "Modem → Display");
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
        assert_eq!(rows[1].label, "Display → Modem");
        assert_eq!(rows[5].label, "Display → Speech");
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
                assert_eq!(row.label, expected.label);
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
            assert_eq!(row.label, "Display → Speech");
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
