use super::{Request, Summary};
use crate::{
    controls::{self, ALIGN, FONTS, TRAINS},
    machine::{ACK0, ACK1, Machine, NAK, Packet, checksum, decode_text},
    speech::{PHRASES, Phrase},
};
use eframe::egui::{self, ComboBox, Ui};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Command {
    Text,
    Departure,
    Clear,
    Store,
    Raw,
}

pub(super) const QUERIES: [(&str, &str); 2] =
    [("Read status", "0200400S"), ("Last departure", "0200400L")];

const COMMANDS: [(Command, &str); 5] = [
    (Command::Text, "Write text"),
    (Command::Departure, "Departure"),
    (Command::Clear, "Clear rows"),
    (Command::Store, "Store message"),
    (Command::Raw, "Raw packet"),
];
const ROWS: [(usize, &str); 3] = [(0, "Upper row"), (1, "Lower row"), (2, "Minutes / train")];

pub(super) struct Composer {
    pub command: Command,
    text: String,
    row: usize,
    font: char,
    align: char,
    clear: u8,
    slot: u8,
    stored_row: usize,
    row_ids: [u8; 2],
    minutes: u8,
    train: u8,
    blink: bool,
    phrase: Option<Phrase>,
}

impl Default for Composer {
    fn default() -> Self {
        Self {
            command: Command::Text,
            text: String::new(),
            row: 0,
            font: '0',
            align: 'l',
            clear: 0,
            slot: 50,
            stored_row: 0,
            row_ids: [23; 2],
            minutes: 2,
            train: 6,
            blink: false,
            phrase: None,
        }
    }
}

impl Composer {
    pub fn select_command(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if ui.available_width() < 520. {
                controls::choice(ui, "modem_command", &mut self.command, &COMMANDS, 156.);
            } else {
                for (command, label) in COMMANDS {
                    ui.selectable_value(&mut self.command, command, label);
                }
            }
        });
    }

    fn packet(&self) -> Result<Packet, &'static str> {
        if matches!(self.command, Command::Text | Command::Store)
            && self.text.chars().count() > Packet::TEXT_LIMIT
        {
            return Err("Use up to 32 characters per row.");
        }
        if self.command == Command::Store && self.slot == 0 {
            return Err("Choose message 01–99. The sign always shows 00 as blank.");
        }
        Ok(match self.command {
            Command::Text => Packet::text(self.row, &self.text, self.font, self.align),
            Command::Clear => Packet::Write(format!("{}200400N", self.clear).into_bytes()),
            Command::Departure => Packet::departure_with_speech(
                self.row_ids,
                self.minutes,
                self.train,
                self.blink,
                self.phrase,
            ),
            Command::Store => Packet::record(self.slot, self.stored_row, &self.text),
            Command::Raw => unreachable!(),
        })
    }

    fn departure(&mut self, ui: &mut Ui, sign: &Machine) {
        let rows = sign.stored_rows();
        for (row, id) in self.row_ids.iter_mut().enumerate() {
            if row == 1 && ui.available_size_before_wrap().x < 305. {
                ui.end_row();
            }
            ui.horizontal(|ui| {
                ui.label(["Upper ID", "Lower ID"][row]);
                controls::numeric(ui, id, 99);
                let name = match rows[row][*id as usize] {
                    Some(text) => decode_text(text),
                    None if *id == 0 => "Blank".to_owned(),
                    None => format!("Not stored · shows {id:02}"),
                };
                ComboBox::from_id_salt(("modem_message", row))
                    .width(ui.available_width().min(181.))
                    .height(185.)
                    .truncate()
                    .selected_text(name.trim())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(id, 0, "00 · Blank");
                        for (number, text) in rows[row].iter().enumerate() {
                            if let Some(text) = text {
                                let title = format!("{number:02} · {}", decode_text(text).trim());
                                ui.selectable_value(id, number as u8, title);
                            }
                        }
                    });
            });
        }
        ui.end_row();
        ui.horizontal(|ui| {
            controls::numeric(ui, &mut self.minutes, 99);
            ui.label("min");
        });
        if ui.available_size_before_wrap().x < 140. {
            ui.end_row();
        }
        ComboBox::from_id_salt("modem_train")
            .width(133.)
            .selected_text(TRAINS[self.train as usize])
            .show_ui(ui, |ui| {
                for (n, name) in TRAINS.iter().enumerate() {
                    ui.selectable_value(&mut self.train, n as u8, *name);
                }
            });
        ui.checkbox(&mut self.blink, "Blink");
        if ui.available_size_before_wrap().x < 155. {
            ui.end_row();
        }
        ComboBox::from_id_salt("modem_phrase")
            .width(148.)
            .selected_text(self.phrase.map_or("No speech", |p| p.name))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.phrase, None, "No speech");
                for phrase in PHRASES {
                    ui.selectable_value(&mut self.phrase, Some(phrase), phrase.name);
                }
            });
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        sign: &Machine,
        raw: &mut String,
        focus: bool,
    ) -> Option<Request> {
        let mut enter = false;
        ui.horizontal_wrapped(|ui| {
            match self.command {
                Command::Text => {
                    controls::choice(ui, "modem_row", &mut self.row, &ROWS, 133.);
                    controls::choice(ui, "modem_font", &mut self.font, &FONTS, 116.);
                    controls::choice(ui, "modem_align", &mut self.align, &ALIGN, 95.);
                }
                Command::Clear => {
                    controls::choice(
                        ui,
                        "modem_clear",
                        &mut self.clear,
                        &[
                            (0, "All rows · both faces"),
                            (1, "Upper row"),
                            (2, "Lower row"),
                            (3, "Minutes / train"),
                        ],
                        175.,
                    );
                }
                Command::Store => {
                    ui.label("Message");
                    controls::numeric(ui, &mut self.slot, 99);
                    controls::choice(
                        ui,
                        "modem_stored_row",
                        &mut self.stored_row,
                        &ROWS[..2],
                        115.,
                    );
                }
                Command::Departure => self.departure(ui, sign),
                Command::Raw => unreachable!(),
            }
            if matches!(self.command, Command::Text | Command::Store) {
                if ui.available_size_before_wrap().x < 165. {
                    ui.end_row();
                }
                let input = ui.add(
                    egui::TextEdit::singleline(&mut self.text)
                        .id_salt("modem_text")
                        .desired_width(ui.available_size_before_wrap().x - 8.)
                        .hint_text(egui::RichText::new("Type text for the sign").weak()),
                );
                enter = input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if enter || focus {
                    input.request_focus();
                }
            }
        });
        if self.command == Command::Store {
            ui.weak("Saves this row for the session and selects its ID in Departure. Use 00 there to blank either row.");
        }
        let packet = match self.packet() {
            Ok(packet) => packet,
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
                return None;
            }
        };
        let Packet::Write(body) = packet else {
            unreachable!()
        };
        let ready =
            !matches!(self.command, Command::Text | Command::Store) || !self.text.is_empty();
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let send = ui.add_enabled(ready, controls::primary("Send")).clicked();
                if ui.button("Edit raw").clicked() {
                    *raw = String::from_utf8(body.clone()).unwrap();
                    self.command = Command::Raw;
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.weak("Packet");
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(body.escape_ascii().to_string())
                                .monospace()
                                .weak(),
                        )
                        .truncate(),
                    );
                });
                if ready && (send || enter) {
                    if self.command == Command::Store {
                        self.row_ids[self.stored_row] = self.slot;
                    }
                    return Some(Request::Modem(Packet::Write(body)));
                }
                None
            },
        )
        .inner
    }
}

pub(super) fn from_station(bytes: &[u8]) -> Option<Summary> {
    use Summary::Signal;
    Some(match bytes {
        b"01\x05" => Signal("Write request"),
        b"00\x05" => Signal("Read request"),
        b"\x04" => Signal("End of transmission"),
        b"\x0401\x05" => Signal("End of transmission · Write request"),
        b"\x0400\x05" => Signal("End of transmission · Read request"),
        [0x10, b'1'] => Signal("Reply received"),
        [2, body @ .., 3, bcc] if checksum(body) == *bcc => describe_command(body)?,
        _ => return None,
    })
}

pub(super) fn to_station(bytes: &[u8]) -> Option<Summary> {
    use Summary::Signal;
    Some(match bytes {
        ACK0 => Signal("Ready to receive"),
        ACK1 => Signal("Packet received"),
        NAK => Summary::Error("Packet rejected"),
        [0x7f, 0x7f, 4, 0x7f, 0x7f] => Signal("End of transmission"),
        [0x7f, 0x7f, 2, body @ .., 3, bcc, 0x7f, 0x7f] if checksum(body) == *bcc => {
            Signal("Controller reply")
        }
        _ => return None,
    })
}

fn describe_command(body: &[u8]) -> Option<Summary> {
    let (header, payload) = Packet::fields(body).ok()?;
    let row = || ROWS[usize::from(header[0] - b'1')].1;
    let face = || match header[1] {
        b'1' => "both faces",
        b'2' => "front",
        _ => "rear",
    };
    let text = || decode_text(payload).replace('\t', "⇥");
    let (action, mut detail) = match header[7] {
        b'T' => {
            let option = |options: &[(char, &'static str)], value: u8| {
                options
                    .iter()
                    .find(|(key, _)| *key == char::from(value))
                    .unwrap_or(&options[0])
                    .1
            };
            let font = option(&FONTS, header[5]);
            let align = option(&ALIGN, header[6]);
            (
                "T  Write text",
                format!("· {} · {} · “{}” · {font} · {align}", row(), face(), text()),
            )
        }
        b'D' => {
            let key = std::str::from_utf8(&header[5..7]).ok()?;
            (
                "D  Store message",
                format!("{key} · {} · “{}”", row(), text()),
            )
        }
        b'N' if header[0] == b'0' => ("N  Clear", "· All rows · both faces".into()),
        b'N' => ("N  Clear", format!("· {} · {}", row(), face())),
        b'E' => (
            "E  Departure",
            format!(
                "· {}",
                describe_departure(std::str::from_utf8(payload).ok()?)?
            ),
        ),
        b'S' => ("S  Select status", String::new()),
        b'L' => ("L  Select last departure", String::new()),
        _ => return None,
    };
    if matches!(header[7], b'S' | b'L' | b'N') && payload == b"00" {
        if !detail.is_empty() {
            detail.push(' ');
        }
        detail.push_str("· Resume timer updates");
    }
    Some(Summary::Command(action, detail))
}

pub(super) fn describe_reply(bytes: &[u8]) -> Option<String> {
    let reply = std::str::from_utf8(bytes).ok()?;
    if let Some(fields) = reply.strip_prefix("0200400L") {
        if fields == "0000000000" {
            return Some("No departure stored".into());
        }
        return describe_departure(fields);
    }
    let status = reply.strip_prefix("02004")?;
    let (controller, speech) =
        status.split_at_checked(if status.starts_with('F') { 2 } else { 1 })?;
    let controller = match controller {
        "O" => "OK",
        "F0" => "just started",
        "F1" => "invalid command or row",
        "F2" => "idle screen",
        "F3" => "version mismatch",
        "F4" => "message bank full",
        _ => return None,
    };
    let speech = match speech {
        "O" => "handshake OK",
        "F0" => "no startup reply",
        "F6" => "no prompt",
        _ => return None,
    };
    Some(format!("Controller {controller} · Speech {speech}"))
}

fn describe_departure(fields: &str) -> Option<String> {
    if fields.len() != 12 || !fields.is_ascii() {
        return None;
    }
    let train = TRAINS.get(fields[3..4].parse::<usize>().ok()?)?;
    let blink = if &fields[2..3] == "1" {
        " blinking"
    } else {
        ""
    };
    let speech = match &fields[8..10] {
        code if code.starts_with('0') => "no speech",
        code => PHRASES
            .iter()
            .find(|p| p.code == code)
            .map_or(code, |p| p.name),
    };
    Some(format!(
        "Rows {} / {} · {} min · {train}{blink} · {speech}",
        &fields[4..6],
        &fields[6..8],
        &fields[..2]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, machine::Display};

    #[test]
    fn command_details_follow_the_controller_fields() {
        for (body, expected) in [
            (
                "22000nmTM{kel{ ",
                "T  Write text · Lower row · front · “Mäkelä ” · Normal · Centre",
            ),
            (
                "11000blTAB",
                "T  Write text · Upper row · both faces · “AB” · Capitals · Left",
            ),
            ("3300400N", "N  Clear · Minutes / train · rear"),
            ("0200400N", "N  Clear · All rows · both faces"),
            ("0200400S00", "S  Select status · Resume timer updates"),
            ("0200400L", "L  Select last departure"),
        ] {
            let Some(Summary::Command(action, detail)) = describe_command(body.as_bytes()) else {
                panic!("Missing command for {body}");
            };
            assert_eq!(format!("{action} {detail}").trim_end(), expected);
        }
    }

    #[test]
    fn text_and_clear_target_the_selected_row() {
        let mut form = Composer {
            text: "Mäkelä ".into(),
            row: 1,
            font: 'n',
            align: 'm',
            ..Default::default()
        };
        let Packet::Write(body) = form.packet().unwrap() else {
            unreachable!()
        };
        assert_eq!(body, b"22000nmTM{kel{ ");
        let mut app = App::new(Default::default(), false);
        app.send_serial(Request::Modem(form.packet().unwrap()));
        app.platform.advance(2.);
        let rows = app.platform.frame().lines;
        assert_eq!(rows[0], [0; 96]);
        assert_ne!(rows[1], [0; 96]);
        form.command = Command::Clear;
        form.clear = 2;
        app.send_serial(Request::Modem(form.packet().unwrap()));
        app.platform.advance(2.);
        assert_eq!(app.platform.frame(), Display::default());
    }

    #[test]
    fn store_and_recall_use_the_live_message_bank() {
        let mut form = Composer {
            command: Command::Store,
            text: "x".repeat(33),
            ..Default::default()
        };
        assert!(form.packet().is_err());
        let mut app = App::new(Default::default(), false);
        for (row, text) in ["Hello", "World"].into_iter().enumerate() {
            form.text = text.into();
            form.stored_row = row;
            app.send_serial(Request::Modem(form.packet().unwrap()));
        }
        form.command = Command::Departure;
        form.row_ids = [form.slot; 2];
        form.phrase = Some(PHRASES[3]);
        form.blink = true;
        app.send_serial(Request::Modem(form.packet().unwrap()));
        app.send_serial(Request::Query(Packet::parse(QUERIES[1].1).unwrap()));
        assert_eq!(app.platform.advance(8.).unwrap().code, "MM");
        let body = app.platform.take_reply().unwrap().unwrap();
        assert_eq!(body, b"0200400L02165050MM30");
        assert_eq!(
            describe_reply(&body).unwrap(),
            "Rows 50 / 50 · 02 min · 6 cars blinking · Mellunmäki"
        );
        let mut reference = crate::machine::Machine::boot();
        let lines = ["Hello", "World"].map(|text| reference.text(0, text, '0', 'l'));
        assert_eq!(app.platform.frame().lines, lines);
    }

    #[test]
    fn departure_labels_follow_the_latest_stored_text_for_each_row() {
        let ctx = egui::Context::default();
        let mut app = App::new(Default::default(), false);
        let labels = |app: &App, row_ids| {
            let mut form = Composer {
                command: Command::Departure,
                row_ids,
                ..Default::default()
            };
            let output = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.horizontal_wrapped(|ui| form.departure(ui, app.platform.modem_sign()));
                });
            });
            output
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<std::collections::HashSet<_>>()
        };
        let initial = labels(&app, [8, 50]);
        assert!(initial.contains("Rautatientorille"));
        assert!(initial.contains("Not stored · shows 50"));
        app.send_serial(Request::Modem(Packet::record(50, 0, "Test")));
        app.send_serial(Request::Modem(
            Packet::parse("2B00450DTill Gr{sviken").unwrap(),
        ));
        app.platform.advance(4.);
        let stored = labels(&app, [50, 50]);
        assert!(stored.contains("Test"));
        assert!(stored.contains("Till Gräsviken"));
        app.send_serial(Request::Modem(Packet::record(50, 0, "Café Töölö")));
        app.platform.advance(2.);
        let updated = labels(&app, [50, 50]);
        assert!(updated.contains("Café Töölö"));
        assert!(!updated.contains("Test"));
        assert!(updated.contains("Till Gräsviken"));
    }

    #[test]
    fn departure_recalls_and_blanks_each_row_independently() {
        let mut sign = crate::machine::Machine::boot();
        sign.send(Packet::record(50, 0, "Test"));
        sign.send(Packet::record(51, 1, "World"));
        let mut reference = crate::machine::Machine::boot();
        let upper = reference.text(0, "Test", '0', 'l');
        let lower = reference.text(1, "World", '0', 'l');
        let blank = [0; 96];
        for (row_ids, lines) in [
            ([50, 51], [upper, lower]),
            ([50, 0], [upper, blank]),
            ([0, 51], [blank, lower]),
            ([0, 0], [blank, blank]),
        ] {
            let form = Composer {
                command: Command::Departure,
                row_ids,
                ..Default::default()
            };
            sign.send(form.packet().unwrap());
            assert_eq!(sign.display().lines, lines, "row IDs {row_ids:?}");
        }
    }

    #[test]
    fn status_shortcut_reads_the_controller_and_explains_faults() {
        let mut app = App::new(Default::default(), false);
        app.send_serial(Request::Query(Packet::parse(QUERIES[0].1).unwrap()));
        assert!(app.platform.take_reply().is_none());
        app.platform.advance(3.);
        let body = app.platform.take_reply().unwrap().unwrap();
        assert_eq!(body, b"02004F0O");
        assert_eq!(
            describe_reply(&body).unwrap(),
            "Controller just started · Speech handshake OK"
        );
        assert_eq!(
            describe_reply(b"02004OF6").unwrap(),
            "Controller OK · Speech no prompt"
        );
        assert_eq!(describe_reply(b"12000blLHELLO"), None);
    }
}
