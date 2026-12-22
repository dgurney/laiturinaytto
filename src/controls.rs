use crate::{
    App, demo,
    face::Layout,
    hsl,
    live::Layout as LiveLayout,
    machine::Packet,
    service::{Clock, Content, Custom, Mode, Source},
    speech::PHRASES,
};
use chrono::{DateTime, Utc};
use chrono_tz::Europe::Helsinki;
use eframe::egui::{
    self, Align2, Button, Color32, ComboBox, DragValue, RichText, Slider, Stroke, Ui, vec2,
};
#[cfg(not(target_arch = "wasm32"))]
use {
    crate::{Command, fullscreen, toggle_fullscreen},
    eframe::egui::ViewportCommand,
};

const ORANGE: Color32 = Color32::from_rgb(255, 132, 67);
const LIGHT: Color32 = Color32::from_rgb(245, 242, 231);
const MUTED: Color32 = Color32::from_rgb(180, 184, 184);
const DARK: Color32 = Color32::from_rgb(23, 24, 24);
pub(crate) const TRAINS: [&str; 7] = [
    "No symbol",
    "2 cars · left",
    "2 cars · middle",
    "2 cars · right",
    "4 cars · left",
    "4 cars · right",
    "6 cars",
];
pub(crate) const FONTS: [(char, &str); 4] = [
    ('0', "Automatic"),
    ('n', "Normal"),
    ('s', "Spaced"),
    ('b', "Capitals"),
];
pub(crate) const ALIGN: [(char, &str); 4] = [
    ('l', "Left"),
    ('m', "Centre"),
    ('r', "Right"),
    ('z', "Modules"),
];

#[derive(PartialEq, Copy, Clone, Hash)]
pub enum Tab {
    Departures,
    Text,
    SmoothScroll,
    Clock,
    Audio,
    Pixels,
    View,
    Demo,
}

pub fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = vec2(8., 6.);
        s.spacing.button_padding = vec2(10., 5.);
        s.spacing.interact_size.y = 26.;
        s.visuals = egui::Visuals::dark();
        s.visuals.override_text_color = Some(LIGHT);
        s.visuals.widgets.inactive.weak_bg_fill = Color32::from_gray(52);
        s.visuals.widgets.hovered.weak_bg_fill = Color32::from_gray(75);
        s.visuals.selection.bg_fill = Color32::from_rgb(136, 61, 26);
        s.visuals.selection.stroke = Stroke::new(1.5_f32, ORANGE);
        s.visuals.window_fill = DARK;
        s.visuals.extreme_bg_color = Color32::from_gray(13);
        s.visuals.slider_trailing_fill = true;
    });
}

pub fn clipboard_available() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window().unwrap().is_secure_context()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        true
    }
}

fn label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(MUTED));
}

fn section(ui: &mut Ui, name: &str, controls: impl FnOnce(&mut Ui)) {
    if ui.available_width() < 330. {
        label(ui, name);
        ui.horizontal_wrapped(controls);
        return;
    }
    ui.horizontal_top(|ui| {
        ui.horizontal(|ui| {
            ui.set_width(88.);
            label(ui, name);
        });
        ui.horizontal_wrapped(controls);
    });
}

fn slider(ui: &mut Ui, name: &str, value: &mut f32) -> egui::Response {
    if ui.available_size_before_wrap().x < ui.spacing().slider_width + 60. {
        ui.end_row();
    }
    label(ui, name);
    ui.add(Slider::new(value, 0.0..=1.0).show_value(false))
}

pub fn modem_wait(ctx: &egui::Context, seconds: u64) {
    egui::Area::new("modem_wait".into())
        .anchor(Align2::CENTER_TOP, vec2(0., 6.))
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(DARK)
                .corner_radius(6)
                .inner_margin(egui::Margin::symmetric(10, 4))
                .show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = 0.;
                    ui.horizontal(|ui| {
                        ui.label("Waiting for modem");
                        let time = format!("{:02}:{:02}", seconds / 60, seconds % 60);
                        ui.label(RichText::new(time).monospace().color(ORANGE));
                    });
                });
        });
}

fn demo_title(ui: &mut Ui) {
    ui.strong("next train takes no passengers")
        .on_hover_text("sooda · Assembly 2013 · Real Wild · Teensy++ 2.0");
}

pub fn primary(text: &str) -> Button<'static> {
    Button::new(RichText::new(text).color(DARK).strong()).fill(ORANGE)
}

fn action(ui: &mut Ui, text: &str) -> bool {
    ui.add(primary(text)).clicked()
}

pub(crate) fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    current: &mut T,
    choices: &[(T, &str)],
    width: f32,
) {
    if ui.available_size_before_wrap().x < width {
        ui.end_row();
    }
    let title = choices.iter().find(|(k, _)| k == current).unwrap().1;
    ComboBox::from_id_salt(id)
        .width(width)
        .selected_text(title)
        .show_ui(ui, |ui| {
            for &(k, name) in choices {
                ui.selectable_value(current, k, name);
            }
        });
}

fn metro_platform(ui: &mut Ui, current: &mut hsl::Platform) {
    ComboBox::from_id_salt("metro_station")
        .width(158.)
        .selected_text(current.station)
        .show_ui(ui, |ui| {
            for stops in hsl::PLATFORMS.chunk_by(|a, b| a.station == b.station) {
                let station = stops[0].station;
                if ui
                    .selectable_label(station == current.station, station)
                    .clicked()
                {
                    *current = *stops
                        .iter()
                        .find(|p| p.number == current.number)
                        .unwrap_or(&stops[0]);
                }
            }
        });
    if ui.available_size_before_wrap().x < 215. {
        ui.end_row();
    }
    let station = current.station;
    for &p in hsl::PLATFORMS.iter().filter(|p| p.station == station) {
        let title = if p.number == 1 {
            "1 · Eastbound"
        } else {
            "2 · Westbound"
        };
        ui.selectable_value(current, p, title)
            .on_hover_text(format!("Platform {} · {} · {}", p.number, p.code, p.id));
    }
}

pub(crate) fn numeric(ui: &mut Ui, value: &mut u8, max: u8) -> bool {
    ui.add(
        DragValue::new(value)
            .range(0..=max)
            .speed(0.15)
            .custom_formatter(|n, _| format!("{n:02.0}")),
    )
    .changed()
}

impl App {
    pub fn overlay(&mut self, ctx: &egui::Context) {
        let area = ctx.content_rect();
        let width = (area.width() - 48.).min(832.);
        let align = if self.demo.is_some() || self.appearance.layout == Layout::Right {
            Align2::LEFT_BOTTOM
        } else {
            Align2::RIGHT_BOTTOM
        };
        let offset = if align == Align2::LEFT_BOTTOM {
            12.
        } else {
            -12.
        };
        egui::Area::new("desk".into())
            .order(egui::Order::Middle)
            .movable(false)
            .anchor(align, vec2(offset, -10.))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(23, 24, 25, 250))
                    .stroke(Stroke::new(1_f32, Color32::from_gray(80)))
                    .inner_margin(12)
                    .corner_radius(10)
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.set_max_height(area.height() - 48.);
                        self.controls_panel(ui);
                    });
            });
    }

    fn controls_panel(&mut self, ui: &mut Ui) {
        if self.demo.is_some() {
            egui::ScrollArea::vertical().show(ui, |ui| self.demo_controls(ui));
            return;
        }
        // Keep navigation at the bottom as pages change height.
        let nav_height = ui.spacing().interact_size.y + 2. * ui.spacing().item_spacing.y + 6.;
        egui::ScrollArea::vertical()
            .id_salt(self.tab)
            .max_height(ui.available_height() - nav_height)
            .show(ui, |ui| match self.tab {
                Tab::Departures => self.departures(ui),
                Tab::Text => self.text(ui),
                Tab::SmoothScroll => self.smooth_scroll(ui),
                Tab::Clock => self.clock(ui),
                Tab::Audio => self.audio(ui),
                Tab::Pixels => self.pixels(ui),
                Tab::View => self.view(ui),
                Tab::Demo => {
                    section(ui, "Demo", |ui| {
                        demo_title(ui);
                        #[cfg(not(target_arch = "wasm32"))]
                        if self.demo_path.is_some() && action(ui, "Play") {
                            self.execute(ui.ctx(), Command::Demo(None));
                            self.controls = self.demo.is_none();
                        }
                        ui.hyperlink_to("Get demo", "https://www.pouet.net/prod.php?which=61659")
                            .on_hover_text(
                                "Drop the ZIP, demo.hex, or BIN file onto the sign to play.",
                            );
                    });
                    if !self.demo_error.is_empty() {
                        ui.colored_label(ORANGE, &self.demo_error);
                    }
                }
            });
        let divider = ui.separator().rect.center().y;
        let tabs = [
            (Tab::Departures, "Departures"),
            (Tab::Text, "Custom text"),
            (Tab::SmoothScroll, "Smooth scroll"),
            (Tab::Pixels, "Pixels"),
            (Tab::Clock, "Clock"),
            (Tab::Audio, "Audio"),
            (Tab::View, "Display"),
            (Tab::Demo, "Demo"),
        ];
        ui.horizontal_wrapped(|ui| {
            if ui.available_width() < 805. {
                choice(ui, "tab", &mut self.tab, &tabs, 134.);
            } else {
                for (tab, name) in tabs {
                    if matches!(tab, Tab::Clock | Tab::Demo) {
                        ui.separator();
                    }
                    let active = self.tab == tab;
                    let text =
                        RichText::new(name)
                            .strong()
                            .color(if active { ORANGE } else { LIGHT });
                    let button = ui.add(Button::new(text).frame_when_inactive(false));
                    let button = match tab {
                        Tab::Text => button.on_hover_text(
                            "Show still text, scroll the top row in steps, or run a countdown.",
                        ),
                        Tab::SmoothScroll => {
                            button.on_hover_text("Scroll both rows on a modified sign.")
                        }
                        _ => button,
                    };
                    if active {
                        ui.painter().hline(
                            button.rect.x_range(),
                            divider,
                            Stroke::new(2_f32, ORANGE),
                        );
                    }
                    if button.clicked() {
                        self.tab = tab;
                    }
                }
            }
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
                |ui| {
                    if ui
                        .button("Done")
                        .on_hover_text("Hide controls   Esc")
                        .clicked()
                    {
                        self.controls = false;
                    }
                    if self.platform.mode != Mode::Service
                        && ui
                            .button(if ui.available_width() < 120. {
                                "Back"
                            } else {
                                "Return to service"
                            })
                            .on_hover_text("Resume the selected source")
                            .clicked()
                    {
                        self.platform.mode = Mode::Service;
                    }
                },
            );
        });
    }

    fn demo_controls(&mut self, ui: &mut Ui) {
        let player = self.demo.as_mut().unwrap();
        ui.horizontal_wrapped(|ui| {
            demo_title(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button("Done")
                    .on_hover_text("Hide controls   Esc")
                    .clicked()
                {
                    self.controls = false;
                }
                if player.display().is_none() {
                    label(ui, "Preparing frames…");
                } else if player.audio.is_err() {
                    label(ui, "No audio output");
                }
            });
        });
        ui.separator();
        let stop = ui
            .horizontal_wrapped(|ui| {
                if action(ui, if player.paused() { "Resume" } else { "Pause" }) {
                    player.pause(!player.paused());
                }
                if ui.button("Restart").clicked() {
                    player.restart();
                }
                let mut seconds = player.seconds();
                let time = |s: usize| format!("{}:{:02}", s / 60, s % 60);
                ui.monospace(time(seconds as usize));
                ui.scope(|ui| {
                    ui.spacing_mut().slider_width = ui.max_rect().width().min(300.);
                    if ui
                        .add(
                            Slider::new(&mut seconds, 0.0..=demo::DURATION as f64)
                                .show_value(false)
                                .smart_aim(false),
                        )
                        .changed()
                    {
                        player.seek(seconds);
                    }
                });
                ui.monospace(time(demo::DURATION));
                ui.separator();
                if let Ok(audio) = &player.audio
                    && slider(ui, "Volume", &mut self.volume).changed()
                    && let Err(error) = audio.set_volume(self.volume)
                {
                    eprintln!("Could not set demo volume ({error})");
                }
                ui.button("Stop demo").clicked()
            })
            .inner;
        if stop {
            self.demo = None;
            self.controls = false;
        }
    }

    fn active_text_mode(&self) -> Option<&'static str> {
        if self.platform.has_scroll() {
            Some("Smooth scroll")
        } else if self.platform.showing_custom_text() {
            Some("Custom text")
        } else {
            None
        }
    }

    fn source_controls(&mut self, ui: &mut Ui) {
        let custom = self.active_text_mode().is_some();
        let manual = !custom && self.platform.source.is_loop();
        let live = self.platform.source.is_hsl();
        section(ui, "Source", |ui| {
            if ui.selectable_label(manual, "Loop").clicked() && !manual {
                self.show_loop();
            }
            let hsl_label = if cfg!(target_arch = "wasm32") {
                "HSL timetable"
            } else {
                "HSL metro"
            };
            if ui
                .selectable_label(!custom && live, hsl_label)
                .on_hover_text("Downloads HSL’s timetable on first use (about 80–90 MB).")
                .clicked()
            {
                if !live {
                    self.show_hsl(self.hsl_platform, LiveLayout::Bilingual);
                } else if custom {
                    self.show_service();
                }
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                let music = matches!(self.platform.source, Source::NowPlaying(_));
                if ui
                    .selectable_label(!custom && music, "Now playing")
                    .on_hover_text(
                        "Show the title, artist, and playback times from a media player.",
                    )
                    .clicked()
                {
                    if !music {
                        self.execute(ui.ctx(), Command::NowPlaying(self.music_player.clone()));
                    } else if custom {
                        self.show_service();
                    }
                }
            }
            if self.platform.source.is_hsl() && self.active_text_mode().is_none() {
                ui.separator();
                ui.hyperlink_to("© HSL · CC BY 4.0", "https://www.hsl.fi/en/opendata");
            }
        });
        if self.active_text_mode().is_some() {
            return;
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Source::NowPlaying(music) = &mut self.platform.source {
            section(ui, "Player", |ui| {
                ComboBox::from_id_salt("music_player")
                    .width(220.)
                    .truncate()
                    .selected_text(self.music_player.as_deref().unwrap_or("Automatic"))
                    .show_ui(ui, |ui| {
                        let players = music.players();
                        let mut selected = self.music_player.as_deref();
                        ui.selectable_value(&mut selected, None, "Automatic")
                            .on_hover_text("Prefer a playing app. Keep the current one on a tie.");
                        for name in &players {
                            ui.selectable_value(&mut selected, Some(name.as_str()), name);
                        }
                        if selected != self.music_player.as_deref() {
                            self.music_player = selected.map(str::to_owned);
                            music.select(self.music_player.clone());
                        }
                    });
                label(ui, music.status());
            });
            return;
        }
        if let Source::Hsl(live) = &mut self.platform.source {
            let mut layout = live.station.layout();
            section(ui, "Station", |ui| {
                metro_platform(ui, &mut self.hsl_platform);
            });
            section(ui, "Layout", |ui| {
                ui.selectable_value(&mut layout, LiveLayout::Bilingual, "Bilingual");
                ui.selectable_value(&mut layout, LiveLayout::TwoDepartures, "Two departures");
                if ui.available_size_before_wrap().x < 215. {
                    ui.end_row();
                } else {
                    ui.separator();
                }
                ui.label("4 cars")
                    .on_hover_text("The train flashes during the last minute.");
                ui.selectable_value(&mut live.station.right, false, "Left");
                ui.selectable_value(&mut live.station.right, true, "Right");
            });
            live.select(self.hsl_platform, layout);
            let count = if layout == LiveLayout::TwoDepartures {
                2
            } else {
                1
            };
            if live.feed.trains.is_empty() {
                label(ui, live.feed.empty_status());
            }
            let now = Utc::now().timestamp();
            for train in live.feed.trains.iter().take(count) {
                section(
                    ui,
                    if train.realtime { "Live" } else { "Scheduled" },
                    |ui| {
                        let arrival = DateTime::from_timestamp(train.arrival, 0)
                            .unwrap()
                            .with_timezone(&Helsinki);
                        ui.label(
                            RichText::new(arrival.format("%H:%M:%S").to_string())
                                .monospace()
                                .color(ORANGE),
                        )
                        .on_hover_text("Helsinki time");
                        ui.strong(&train.destination);
                        let seconds = train.arrival - now;
                        if seconds >= 3600 {
                            label(
                                ui,
                                &format!("in {} h {} min", seconds / 3600, seconds / 60 % 60),
                            );
                        } else if seconds > 0 {
                            label(
                                ui,
                                &format!("in {} min {:02} s", seconds / 60, seconds % 60),
                            );
                        } else {
                            label(ui, "Due");
                        }
                    },
                );
            }
            if let Some((source, error)) = live.feed.error() {
                ui.colored_label(ORANGE, format!("{source} unavailable · retrying"))
                    .on_hover_text(error);
            }
        }
    }

    fn departures(&mut self, ui: &mut Ui) {
        self.source_controls(ui);
        let text_mode = self.active_text_mode();
        let custom = text_mode.is_some();
        if !custom && !self.platform.source.is_loop() {
            return;
        }
        let p = &mut self.platform;
        let s = &mut p.schedule;
        let previous = s.active().clone();
        let mut restart = false;
        let mut announce = None;
        section(ui, if custom { "On display" } else { "Departure" }, |ui| {
            let title = |i: usize| {
                let msg = &p.bank[i];
                format!("{:02}   {}", msg.number, msg.text[0].trim())
            };
            let selected = (!custom).then_some(&previous.content);
            let current = match (text_mode, &previous.content) {
                (Some(name), _) => name.into(),
                (_, Content::Stored(i)) => title(*i),
                (_, Content::Custom(_)) => "Custom text".into(),
            };
            ComboBox::from_id_salt("message")
                .width(216.)
                .truncate()
                .height(148.)
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for (i, msg) in p.bank.iter().enumerate() {
                        if ui
                            .selectable_label(selected == Some(&Content::Stored(i)), title(i))
                            .on_hover_text(msg.text[1].trim())
                            .clicked()
                        {
                            let service = s.edit();
                            service.content = Content::Stored(i);
                            service.apply_message_display_defaults(msg.number);
                            restart = true;
                        }
                    }
                });
            if custom {
                return;
            }
            if ui.available_size_before_wrap().x < 165. {
                ui.end_row();
            }
            label(ui, "Duration");
            numeric(ui, &mut s.edit().minutes, 99);
            ui.label(":");
            numeric(ui, &mut s.edit().seconds, 59);
            let service = s.edit();
            let cars_width = 142.;
            if ui.available_size_before_wrap().x < cars_width {
                ui.end_row();
            }
            ComboBox::from_id_salt("cars")
                .width(cars_width)
                .selected_text(TRAINS[service.train as usize])
                .show_ui(ui, |ui| {
                    for (i, &item) in TRAINS.iter().enumerate() {
                        ui.selectable_value(&mut service.train, i as u8, item);
                    }
                });
            ui.checkbox(&mut service.show_time, "Minutes");
            ui.checkbox(&mut service.blink, "Blink")
                .on_hover_text("Flash the train symbol during the last minute");
        });
        if custom {
            if restart {
                p.restart();
            }
            return;
        }
        section(ui, "Playback", |ui| {
            let seconds = p.remaining.ceil() as u32;
            ui.label(
                RichText::new(format!("{:02}:{:02}", seconds / 60, seconds % 60))
                    .monospace()
                    .color(ORANGE),
            );
            if ui
                .button(if s.paused { "Run" } else { "Pause" })
                .on_hover_text("Pause the countdown   Space")
                .clicked()
            {
                s.paused = !s.paused;
            }
            if ui.button("Restart").clicked() {
                restart = true;
            }
            choice(
                ui,
                "rate",
                &mut s.speed,
                &[(1., "1×"), (5., "5×"), (15., "15×"), (60., "60×")],
                62.,
            );
            ui.separator();
            label(ui, &format!("{} / {}", s.current + 1, s.list.len()));
            if ui.button("Previous").clicked() {
                s.step(-1);
                restart = true;
            }
            if ui
                .button("Next")
                .on_hover_text("Next departure   N")
                .clicked()
            {
                s.step(1);
                restart = true;
            }
            if ui
                .button("+ Add")
                .on_hover_text("Copy this departure, then choose its destination")
                .clicked()
            {
                s.list.insert(s.current + 1, s.active().clone());
                s.current += 1;
                restart = true;
            }
            if ui
                .add_enabled(s.list.len() > 1, Button::new("Remove"))
                .clicked()
            {
                s.list.remove(s.current);
                s.current = s.current.min(s.list.len() - 1);
                restart = true;
            }
            if let Some(phrase) = s.active().phrase(&p.bank)
                && ui
                    .button("Announce")
                    .on_hover_text("Play this announcement   A")
                    .clicked()
            {
                announce = Some(phrase);
            }
        });
        if let Some(phrase) = announce {
            self.announce(phrase);
        }
        if restart || previous != *self.platform.schedule.active() {
            if self.platform.schedule.active().duration() == 1. {
                self.platform.schedule.edit().seconds = 1;
            }
            self.platform.restart();
        }
    }

    fn text_rows(&mut self, ui: &mut Ui) {
        let rows = [("Top", "Swap"), ("Bottom", "Copy current")];
        for (i, (name, button)) in rows.into_iter().enumerate() {
            section(ui, name, |ui| {
                let button_width = 98.;
                let width = ui.available_width() - button_width - ui.spacing().item_spacing.x;
                ui.add_sized(
                    [width.max(60.), 26.],
                    egui::TextEdit::singleline(&mut self.draft.lines[i])
                        .char_limit(512)
                        .margin(5),
                );
                let saved = &self.platform.schedule.saved_text;
                let size = [button_width, 26.];
                if i == 0 {
                    if ui
                        .add_sized(size, Button::new(button))
                        .on_hover_text("Swap the two rows")
                        .clicked()
                    {
                        self.draft.lines.swap(0, 1);
                    }
                    return;
                }
                let mut copy_departure = false;
                if saved.is_empty() {
                    copy_departure = ui
                        .add_sized(size, Button::new(button))
                        .on_hover_text("Copy both rows from the current departure")
                        .clicked();
                } else {
                    ComboBox::from_id_salt("copy_text")
                        .width(button_width)
                        .selected_text("Copy from")
                        .show_ui(ui, |ui| {
                            ui.set_min_width(240.);
                            copy_departure =
                                ui.selectable_label(false, "Current departure").clicked();
                            for text in saved {
                                let title = text.lines.join(" / ");
                                if ui
                                    .add(Button::selectable(false, &title).truncate())
                                    .on_hover_text(title)
                                    .clicked()
                                {
                                    self.draft = text.clone();
                                }
                            }
                        });
                }
                if copy_departure
                    && let Content::Stored(i) = self.platform.schedule.active().content
                {
                    self.draft = Custom {
                        lines: self.platform.bank[i]
                            .text
                            .clone()
                            .map(|t| t.trim().to_owned()),
                        ..Default::default()
                    };
                }
            });
        }
    }

    fn smooth_scroll(&mut self, ui: &mut Ui) {
        self.text_rows(ui);
        section(ui, "Modified sign", |ui| {
            choice(ui, "font", &mut self.draft.font, &FONTS, 116.);
            let active = self.platform.has_scroll();
            if ui
                .add(primary(if active { "Restart" } else { "Start scrolling" }))
                .on_hover_text(
                    "Scroll these rows from the beginning, bypassing the original controller.",
                )
                .clicked()
            {
                self.platform.start_scroll(&self.draft);
                self.controls = false;
            }
            if active {
                let moving = self.platform.moving();
                if ui
                    .button(if moving { "Stop" } else { "Resume" })
                    .on_hover_text(if moving {
                        "Freeze both rows here"
                    } else {
                        "Continue from this position"
                    })
                    .clicked()
                {
                    self.platform.toggle_scroll();
                    self.controls = false;
                }
            }
            label(ui, "12 columns/s");
        });
    }

    fn text(&mut self, ui: &mut Ui) {
        self.text_rows(ui);
        let [top, bottom] = self.draft.lines.each_ref().map(|line| line.chars().count());
        let long = top.max(bottom) > Packet::TEXT_LIMIT;
        let limit = "Still text and countdowns allow up to 32 characters per row.";
        section(ui, "Original sign", |ui| {
            choice(ui, "font", &mut self.draft.font, &FONTS, 116.);
            choice(ui, "align", &mut self.draft.alignment, &ALIGN, 94.);
            if ui
                .add_enabled(!long, primary("Show text"))
                .on_hover_text("Send the top row, then the bottom row over the 600-baud modem.")
                .on_disabled_hover_text(limit)
                .clicked()
            {
                self.platform.modem_text(&self.draft);
                self.controls = false;
            }
            ui.separator();
            ui.label("Scroll top")
                .on_hover_text("Original controller · 600 baud modem");
            for (fine, name) in [(false, "24 columns"), (true, "6 columns")] {
                let ready = if bottom > Packet::TEXT_LIMIT {
                    Err("The fixed bottom row accepts up to 32 characters.")
                } else {
                    Packet::check_marquee(&self.draft.lines[0], fine)
                };
                let button = ui.add_enabled(ready.is_ok(), Button::new(name));
                if let Err(message) = ready {
                    button.on_disabled_hover_text(message);
                } else if button
                    .on_hover_text(if fine {
                        "Move one mixed-case letter at a time. The bottom row stays still."
                    } else {
                        "Move five fixed-width capitals at a time. The bottom row stays still."
                    })
                    .clicked()
                {
                    self.platform.modem_scroll(&self.draft, fine);
                    self.controls = false;
                }
            }
            ui.separator();
            if ui
                .add_enabled(!long, Button::new("2 min countdown"))
                .on_disabled_hover_text(limit)
                .on_hover_text("Run the ROM timer with both rows left-aligned and a six-car train.")
                .clicked()
            {
                self.platform.modem_countdown(&self.draft.lines);
                self.controls = false;
            }
        });
    }

    fn clock(&mut self, ui: &mut Ui) {
        let now = self.clock_seconds();
        let mut h = (now / 3600) as u8;
        let mut m = (now / 60 % 60) as u8;
        let mut rate = match self.clock {
            Clock::Manual { speed, .. } => speed,
            _ => 0.,
        };
        section(ui, "Time", |ui| {
            let system = if self.live_track().is_some() {
                "Helsinki time"
            } else {
                "System time"
            };
            if ui
                .selectable_label(self.clock == Clock::System, system)
                .clicked()
            {
                self.clock = Clock::System;
            }
            if ui
                .selectable_label(self.clock != Clock::System, "Manual")
                .clicked()
            {
                self.clock = Clock::Manual {
                    seconds: now as f64,
                    speed: rate,
                };
            }
            ui.separator();
            let hour_changed = numeric(ui, &mut h, 23);
            ui.label(":");
            let minute_changed = numeric(ui, &mut m, 59);
            if hour_changed || minute_changed {
                self.clock = Clock::Manual {
                    seconds: f64::from(h) * 3600. + f64::from(m) * 60.,
                    speed: rate,
                };
            }
            for (name, delta) in [
                ("−1 h", -3600.),
                ("−1 min", -60.),
                ("+1 min", 60.),
                ("+1 h", 3600.),
            ] {
                if ui.button(name).clicked() {
                    self.clock = Clock::Manual {
                        seconds: (now as f64 + delta).rem_euclid(86400.),
                        speed: rate,
                    };
                }
            }
        });
        section(ui, "Speed", |ui| {
            for (value, name) in [
                (0., "Stopped"),
                (1., "1×"),
                (10., "10×"),
                (60., "60×"),
                (600., "600×"),
            ] {
                if ui
                    .selectable_label(self.clock != Clock::System && rate == value, name)
                    .clicked()
                {
                    rate = value;
                    self.clock = Clock::Manual {
                        seconds: now as f64,
                        speed: rate,
                    };
                }
            }
        });
    }

    fn audio(&mut self, ui: &mut Ui) {
        section(ui, "Recordings", |ui| {
            for phrase in PHRASES {
                if ui
                    .button(phrase.name)
                    .on_hover_text(format!("{}.", phrase.code))
                    .clicked()
                {
                    self.preview_phrase(phrase);
                }
            }
        });
        section(ui, "Playback", |ui| {
            if ui
                .button("Play all")
                .on_hover_text(format!(
                    "Play the directory alphabetically (@A+.A) · {}",
                    crate::speech::version()
                ))
                .clicked()
            {
                self.play_direct(b"@A+.A");
            }
            if ui
                .button("ROM cycle")
                .on_hover_text(
                    "One pass of the standalone boot program. Each announcement plays twice.",
                )
                .clicked()
            {
                let output = self.gsp.execute(crate::speech::gsp::Input::Cycle).unwrap();
                self.play(output.recording().unwrap());
            }
            if ui
                .add_enabled(
                    self.audio.is_some()
                        || matches!(self.speech_status(), crate::serial::SpeechStatus::Busy(_)),
                    Button::new("Stop"),
                )
                .clicked()
            {
                self.stop_audio();
            }
            ui.separator();
            if slider(ui, "Volume", &mut self.volume).changed()
                && let Some(audio) = &self.audio
                && let Err(e) = audio.set_volume(self.volume)
            {
                self.audio_error = e;
            }
            if let Some(a) = &self.audio {
                let name = if a.code.len() > 2 {
                    "Sequence"
                } else {
                    &a.code
                };
                ui.label(RichText::new(format!("Playing  {name}")).color(ORANGE))
                    .on_hover_text(&a.code);
            }
        });
        if self.platform.source.is_loop() {
            section(ui, "Loop", |ui| {
                let s = &mut self.platform.schedule;
                let available = s.active().phrase(&self.platform.bank).is_some();
                if ui.checkbox(&mut s.announce, "Auto announce").changed() && available {
                    self.platform.send_departure();
                }
                if available {
                    label(
                        ui,
                        "Announce when the sign updates and repeat about every 30 seconds.",
                    );
                } else {
                    label(ui, "No recording for this message");
                }
            });
        }
        if !self.audio_error.is_empty() {
            ui.colored_label(ORANGE, &self.audio_error);
        }
    }

    fn pixels(&mut self, ui: &mut Ui) {
        let clipboard = clipboard_available();
        section(ui, "Direct", |ui| {
            if ui.add(primary("Draw"))
                .on_hover_text("Draw directly on the LCDs. Left draws, right erases. Hold Shift for individual segments. Esc finishes drawing.")
                .clicked() {
                if self.platform.mode != Mode::Artwork {
                    self.platform.art = self.platform.frame();
                }
                self.platform.mode = Mode::Artwork;
                self.controls = false;
                self.drawing = true;
            }
            if ui.button("Clear").clicked() {
                self.platform.art = Default::default();
                self.platform.mode = Mode::Artwork;
            }
            if ui.button("Invert").clicked() {
                let mut frame = self.platform.frame();
                for word in frame.lines.iter_mut().flatten().chain(&mut frame.info) {
                    *word ^= 0x7fffff;
                }
                self.platform.art = frame;
                self.platform.mode = Mode::Artwork;
            }
            if ui
                .add_enabled(clipboard, Button::new("Copy bits"))
                .on_disabled_hover_text("Copying requires HTTPS or localhost")
                .on_hover_text("Copy a frame command for --stdin")
                .clicked()
            {
                ui.ctx()
                    .copy_text(format!("frame {}", self.platform.frame().bits()));
            }
        });
        section(ui, "Modem", |ui| {
            if ui
                .button("Send")
                .on_hover_text("Approximate this picture with three text writes on the front face")
                .clicked()
            {
                let frame = self.platform.frame();
                self.platform.send_image(&frame);
                self.controls = false;
            }
            if ui
                .add_enabled(clipboard, Button::new("Copy packets"))
                .on_disabled_hover_text("Copying requires HTTPS or localhost")
                .on_hover_text("Copy the three modem commands for --stdin or --probe")
                .clicked()
            {
                ui.ctx().copy_text(self.platform.frame().packet_script());
            }
        });
        if !self.image_error.is_empty() {
            ui.colored_label(ORANGE, &self.image_error);
        }
    }

    pub fn reset_dialog(&mut self, ctx: &egui::Context) -> bool {
        let dialog = egui::Modal::new("full reset".into())
            .frame(egui::Frame::popup(&ctx.style()).inner_margin(16))
            .show(ctx, |ui| {
                ui.heading("Reset the sign?");
                ui.label(if self.persist {
                    "This clears saved departures, custom text, and drawings."
                } else {
                    "This clears this session’s departures, custom text, and drawings."
                });
                label(
                    ui,
                    "All settings return to their defaults and the controller restarts.",
                );
                ui.add_space(4.);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        ui.close();
                    }
                    action(ui, "Reset and reboot")
                })
                .inner
            });
        if dialog.should_close() {
            self.confirm_reset = false;
        }
        dialog.inner
    }

    fn view(&mut self, ui: &mut Ui) {
        section(ui, "Layout", |ui| {
            let old = self.appearance.layout;
            choice(
                ui,
                "layout",
                &mut self.appearance.layout,
                &[
                    (Layout::Left, "Clock left"),
                    (Layout::Right, "Clock right"),
                    (Layout::NoClock, "No clock"),
                ],
                124.,
            );
            if old != self.appearance.layout {
                self.appearance.info_left = self.appearance.layout == Layout::Right;
                #[cfg(not(target_arch = "wasm32"))]
                if !fullscreen(ui.ctx()) {
                    self.resize(ui.ctx());
                }
            }
            ui.checkbox(&mut self.appearance.info_left, "Time on left");
            if let Some(track) = self.live_track() {
                label(ui, &format!("Raide {track} Spår"));
            } else {
                choice(
                    ui,
                    "track",
                    &mut self.appearance.track,
                    &[
                        (0, "No decal"),
                        (1, "Raide 1 Spår"),
                        (2, "Raide 2 Spår"),
                        (3, "Raide 3 Spår"),
                    ],
                    126.,
                );
            }
            slider(ui, "Light", &mut self.appearance.light);
        });
        section(ui, "Controller", |ui| {
            for (name, mode) in [
                ("Blank", Mode::Blank),
                ("All on", Mode::All),
                ("Boot", Mode::Boot(0.)),
            ] {
                if ui.button(name).clicked() {
                    self.platform.mode = mode;
                    self.controls = false;
                }
            }
            if ui
                .button("Wait for modem")
                .on_hover_text("Clear the sign and let the controller time out after 2½–3 minutes.")
                .clicked()
            {
                self.platform.wait_for_modem();
                self.controls = false;
            }
            if ui
                .button("Self-test")
                .on_hover_text("Run the controller's DIP switch test through WD-Test")
                .clicked()
            {
                self.platform.mode = Mode::Diagnostics(0.);
                self.controls = false;
            }
            if matches!(
                self.platform.mode,
                Mode::Direct | Mode::WaitingForModem | Mode::Diagnostics(_)
            ) {
                ui.checkbox(&mut self.platform.rear, "Rear face");
            }
            ui.separator();
            if ui.button("Serial console").clicked() {
                self.monitor.open(ui.ctx());
                self.controls = false;
            }
            if ui.button("Reset…").clicked() {
                self.confirm_reset = true;
            }
        });
        #[cfg(not(target_arch = "wasm32"))]
        section(ui, "Window", |ui| {
            if ui.button("Smaller").clicked() {
                self.width = (self.width - 100.).max(900.);
                self.resize(ui.ctx());
            }
            if ui.button("Larger").clicked() {
                self.width = (self.width + 100.).min(3600.);
                self.resize(ui.ctx());
            }
            if ui.button("Fullscreen").on_hover_text("F11").clicked() {
                toggle_fullscreen(ui.ctx());
            }
            if ui.checkbox(&mut self.pinned, "Always on top").changed() {
                let level = if self.pinned {
                    egui::WindowLevel::AlwaysOnTop
                } else {
                    egui::WindowLevel::Normal
                };
                ui.ctx()
                    .send_viewport_cmd(ViewportCommand::WindowLevel(level));
            }
            ui.separator();
            if ui.button("Minimise").clicked() {
                ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            if ui.button("Quit").clicked() {
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn departures_distinguishes_both_text_modes_from_service() {
        let ctx = egui::Context::default();
        let labels = |app: &mut App| {
            let output = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.departures(ui));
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
        let mut app = App::new(Default::default(), false);
        app.platform.restart();
        let service = labels(&mut app);
        assert!(service.contains("Departure"));
        app.platform.start_scroll(&app.draft);
        let scroll = labels(&mut app);
        assert!(scroll.contains("Smooth scroll"));
        assert!(!scroll.contains("Playback"));

        app.platform.modem_text(&app.draft);
        let shown = labels(&mut app);
        assert!(shown.contains("Custom text"));
        assert!(!shown.contains("Smooth scroll"));
        assert!(!shown.contains("Playback"));

        app.show_service();
        assert_eq!(labels(&mut app), service);
        assert!(!app.platform.has_scroll());
    }
}
