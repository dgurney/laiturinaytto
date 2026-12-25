mod art;
#[cfg_attr(target_arch = "wasm32", path = "web/audio.rs")]
mod audio;
#[cfg(not(target_arch = "wasm32"))]
mod commands;
mod controls;
mod demo;
mod face;
mod hsl;
mod live;
mod machine;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod music;
mod serial;
mod service;
mod speech;
#[cfg(target_arch = "wasm32")]
mod web;

use chrono::{Timelike, Utc};
use chrono_tz::Europe::Helsinki;
use controls::Tab;
use eframe::egui::{self, Color32, Key};
use face::{Appearance, Face};
use serial::Request;
use service::{Clock, Custom, Mode, Platform, Schedule, Source};
use speech::{
    Phrase, Playback, Recording,
    gsp::{Gsp, Input, Output},
};
use web_time::{Duration, Instant};
#[cfg(not(target_arch = "wasm32"))]
use {
    commands::Command,
    eframe::egui::{ViewportCommand, vec2},
    speech::PHRASES,
    std::{
        path::{Path, PathBuf},
        sync::mpsc::Receiver,
    },
};

#[cfg(not(target_arch = "wasm32"))]
const DEFAULT_WIDTH: f32 = 1322.;

#[cfg(not(target_arch = "wasm32"))]
const SETTINGS_KEY: &str = eframe::APP_KEY;
#[cfg(target_arch = "wasm32")]
const SETTINGS_KEY: &str = env!("CARGO_PKG_NAME");

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Settings {
    schedule: Schedule,
    appearance: Appearance,
    volume: f32,
    draft: Custom,
    #[cfg(not(target_arch = "wasm32"))]
    demo_path: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schedule: Default::default(),
            appearance: Default::default(),
            volume: 0.6,
            draft: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            demo_path: demo::default_path().filter(|path| path.is_file()),
        }
    }
}

struct App {
    face: Face,
    appearance: Appearance,
    platform: Platform,
    hsl_platform: hsl::Platform,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    music_player: Option<String>,
    draft: Custom,
    clock: Clock,
    demo: Option<demo::Player>,
    #[cfg(not(target_arch = "wasm32"))]
    demo_path: Option<PathBuf>,
    demo_error: String,
    audio: Option<Playback>,
    gsp: Gsp,
    speech_busy_until: Instant,
    monitor: serial::Monitor,
    audio_error: String,
    image_error: String,
    drawing: bool,
    volume: f32,
    #[cfg(not(target_arch = "wasm32"))]
    input: Option<Receiver<Command>>,
    last: Instant,
    controls: bool,
    tab: Tab,
    confirm_reset: bool,
    persist: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pinned: bool,
    #[cfg(not(target_arch = "wasm32"))]
    width: f32,
}

impl App {
    fn from_context(cc: &eframe::CreationContext<'_>, persist: bool) -> Self {
        controls::style(&cc.egui_ctx);
        let settings = cc
            .storage
            .filter(|_| persist)
            .and_then(|s| eframe::get_value(s, SETTINGS_KEY))
            .unwrap_or_default();
        Self::new(settings, persist)
    }

    fn new(settings: Settings, persist: bool) -> Self {
        Self {
            platform: Platform::new(settings.schedule),
            hsl_platform: hsl::DEFAULT,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            music_player: None,
            appearance: settings.appearance,
            face: Face::default(),
            draft: settings.draft,
            clock: Clock::System,
            demo: None,
            #[cfg(not(target_arch = "wasm32"))]
            demo_path: settings.demo_path,
            demo_error: String::new(),
            volume: settings.volume,
            audio: None,
            gsp: Gsp::default(),
            speech_busy_until: Instant::now(),
            monitor: Default::default(),
            audio_error: String::new(),
            image_error: String::new(),
            drawing: false,
            last: Instant::now(),
            controls: false,
            tab: Tab::Departures,
            confirm_reset: false,
            persist,
            #[cfg(not(target_arch = "wasm32"))]
            pinned: false,
            #[cfg(not(target_arch = "wasm32"))]
            width: DEFAULT_WIDTH,
            #[cfg(not(target_arch = "wasm32"))]
            input: None,
        }
    }

    fn full_reset(&mut self, ctx: &egui::Context) {
        let console_open = self.monitor.is_open();
        #[cfg(not(target_arch = "wasm32"))]
        let input = {
            if self.pinned {
                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
            }
            if fullscreen(ctx) {
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
            }
            self.input.take()
        };
        ctx.data_mut(|data| data.remove_by_type::<egui::text_edit::TextEditState>());
        *self = Self::new(Settings::default(), self.persist);
        if console_open {
            self.monitor.open(ctx);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.input = input;
            self.resize(ctx);
        }
        ctx.request_repaint();
    }

    fn announce(&mut self, phrase: Phrase) {
        if self.platform.mode == Mode::Service {
            self.platform.announce(phrase);
        } else {
            self.preview_phrase(phrase);
        }
    }

    fn preview_phrase(&mut self, phrase: Phrase) {
        self.play_direct(format!("{}.", phrase.code).as_bytes());
    }

    fn play_direct(&mut self, command: &[u8]) {
        let output = Gsp::default().send(command).unwrap();
        self.platform.serial.direct(command, &output, false);
        self.play(output.recording().unwrap());
    }

    fn send_serial(&mut self, request: Request) {
        match request {
            Request::Modem(packet) => {
                self.demo = None;
                self.platform.direct().transmit(packet);
            }
            Request::Query(selector) => {
                self.demo = None;
                let link = self.platform.direct();
                link.transmit(selector);
                link.transmit(machine::Packet::Read);
            }
            Request::Speech(input) => match self.speech_output(input) {
                Ok(output) => {
                    if let Some(recording) = output.recording() {
                        self.play(recording);
                    }
                }
                Err(error) => self.platform.serial.error(error),
            },
        }
    }

    fn speech_status(&self) -> serial::SpeechStatus {
        let remaining = self
            .speech_busy_until
            .saturating_duration_since(Instant::now());
        if !remaining.is_zero() {
            serial::SpeechStatus::Busy(remaining)
        } else if self.gsp.in_directory() {
            serial::SpeechStatus::Directory
        } else {
            serial::SpeechStatus::Ready
        }
    }

    fn speech_output(&mut self, input: Input) -> Result<Output, &'static str> {
        let Input::Serial(bytes) = input else {
            return self.gsp.execute(input);
        };
        let log = &mut self.platform.serial;
        if Instant::now() < self.speech_busy_until {
            log.ignored(&bytes);
            return Ok(Output::default());
        }
        let directory = self.gsp.in_directory();
        let (output, received) = self.gsp.send_until_playback(&bytes).inspect_err(|_| {
            log.direct(&bytes, &Output::default(), directory);
        })?;
        log.direct(&bytes[..received], &output, directory);
        log.ignored(&bytes[received..]);
        if !output.samples.is_empty() {
            let duration =
                Duration::from_secs_f64(output.samples.len() as f64 / speech::RATE as f64);
            self.speech_busy_until = Instant::now() + duration;
        }
        Ok(output)
    }

    fn stop_audio(&mut self) {
        self.audio = None;
        self.speech_busy_until = Instant::now();
    }

    fn play(&mut self, recording: Recording) {
        self.audio = None;
        self.audio_error.clear();
        match Playback::start(recording, self.volume) {
            Ok(audio) => self.audio = Some(audio),
            Err(error) => self.audio_failed(&error),
        }
    }

    fn audio_failed(&mut self, error: &str) {
        self.audio = None;
        self.audio_error = format!("Audio output failed ({error})");
        eprintln!("{}", self.audio_error);
        self.controls = true;
        self.tab = Tab::Audio;
    }

    fn live_track(&self) -> Option<u8> {
        self.platform
            .source
            .is_hsl()
            .then_some(self.hsl_platform.number)
    }

    fn clock_seconds(&self) -> u32 {
        if self.platform.source.is_hsl() && self.clock == Clock::System {
            return Utc::now()
                .with_timezone(&Helsinki)
                .num_seconds_from_midnight();
        }
        self.clock.seconds() as u32
    }

    fn show_hsl(&mut self, platform: hsl::Platform, layout: live::Layout) {
        self.hsl_platform = platform;
        if let Source::Hsl(live) = &mut self.platform.source {
            live.select(platform, layout);
        } else {
            let mut live = live::Live::new(platform);
            live.station.set_layout(layout);
            self.platform.source = Source::Hsl(Box::new(live));
        }
        self.show_service();
    }

    fn show_loop(&mut self) {
        self.platform.source = Source::Loop;
        self.show_service();
    }

    fn show_service(&mut self) {
        if !self.platform.source.is_loop() {
            self.audio = None;
        }
        if !matches!(self.platform.mode, Mode::Boot(_)) {
            self.platform.mode = Mode::Service;
        }
        self.tab = Tab::Departures;
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn play_demo(&mut self, path: Option<PathBuf>) -> Result<(), String> {
        let path = path
            .or_else(|| self.demo_path.clone())
            .ok_or("Supply sooda’s release ZIP, demo.hex, or the converted BIN file.")?;
        let firmware = demo::Firmware::load(&path)?;
        self.demo_path = Some(path);
        self.start_demo(firmware);
        Ok(())
    }

    fn start_demo(&mut self, firmware: demo::Firmware) {
        self.demo_error.clear();
        self.audio = None;
        self.drawing = false;
        self.confirm_reset = false;
        self.tab = Tab::Demo;
        self.demo = Some(demo::Player::new(firmware, self.volume));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn execute(&mut self, ctx: &egui::Context, cmd: Command) {
        if let Some(player) = &self.demo {
            match cmd {
                Command::Pause(paused) => return player.pause(paused),
                Command::Demo(None) => return player.restart(),
                Command::Clock(_) | Command::Quit => {}
                _ => self.demo = None,
            }
        }
        match cmd {
            Command::Live(layout, platform) => self.show_hsl(platform, layout),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Command::NowPlaying(player) => {
                self.music_player = player.clone();
                if let Source::NowPlaying(music) = &mut self.platform.source {
                    music.select(player);
                } else {
                    self.platform.source = Source::NowPlaying(Box::new(music::Music::new(player)));
                }
                self.show_service();
            }
            Command::Loop => self.show_loop(),
            Command::Demo(path) => {
                if let Err(error) = self.play_demo(path) {
                    eprintln!("{error}");
                    self.demo_error = error;
                    self.controls = true;
                    self.tab = Tab::Demo;
                }
            }
            Command::Packet(packet) => self.platform.direct().transmit(packet),
            Command::Marquee(frames) => self.platform.direct().repeat(frames),
            Command::Rear(rear) => self.platform.rear = rear,
            Command::Gsp(input) => match self.speech_output(input) {
                Ok(output) => {
                    print!("{output}");
                    if let Some(recording) = output.recording() {
                        self.play(recording);
                    }
                }
                Err(error) => eprintln!("{error}"),
            },
            Command::Frame(frame) => {
                self.platform.art = *frame;
                self.platform.mode = Mode::Artwork;
            }
            Command::Image { path, modem } => {
                self.show_image(
                    machine::Display::from_png(&path, self.appearance.info_left),
                    modem,
                );
            }
            Command::Show(n, time, train) => self.platform.select(n, time, train),
            Command::Scroll(text) => {
                self.tab = Tab::SmoothScroll;
                self.platform.start_scroll(&text);
                self.draft = text;
            }
            Command::Text(text) => {
                self.tab = Tab::Text;
                self.platform.modem_text(&text);
                self.draft = text;
            }
            Command::Say(p) => self.preview_phrase(p),
            Command::Stop => self.stop_audio(),
            Command::Clock(clock) => self.clock = clock,
            Command::Pause(p) => {
                if let Mode::SmoothScroll { paused } = &mut self.platform.mode {
                    *paused = p;
                } else if self.platform.source.is_loop() {
                    self.platform.schedule.paused = p;
                    self.platform.mode = Mode::Service;
                }
            }
            Command::Next => {
                if self.platform.source.is_loop() {
                    self.platform.next(1);
                }
            }
            Command::Mode(mode) => self.platform.mode = mode,
            Command::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn resize(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(
            self.width,
            self.width / self.appearance.aspect(),
        )));
    }

    fn show_image(&mut self, image: image::ImageResult<machine::Display>, modem: bool) {
        self.image_error.clear();
        match image {
            Ok(frame) => {
                if modem {
                    self.platform.send_image(&frame);
                } else {
                    self.platform.art = frame;
                    self.platform.mode = Mode::Artwork;
                }
                self.controls = false;
            }
            Err(e) => {
                self.image_error = format!("Could not read the image ({e})");
                eprintln!("{}", self.image_error);
                self.controls = true;
                self.tab = Tab::Pixels;
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn handle_input(&mut self, ctx: &egui::Context) {
        // Limit the work per frame even when a pipe has a continuous producer.
        for _ in 0..8 {
            let Some(cmd) = self.input.as_ref().and_then(|input| input.try_recv().ok()) else {
                break;
            };
            self.execute(ctx, cmd);
            ctx.request_repaint();
        }
        if let Some(path) = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()))
        {
            let extension = path.extension().unwrap_or_default().to_ascii_lowercase();
            if matches!(extension.to_str(), Some("zip" | "hex" | "bin")) {
                self.execute(ctx, Command::Demo(Some(path)));
                self.controls = self.demo.is_none();
            } else {
                self.execute(ctx, Command::Image { path, modem: false });
            }
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        let pressed = |key| ctx.input(|i| i.key_pressed(key));
        if pressed(Key::F1) {
            self.controls = !self.controls;
        }
        if pressed(Key::Escape) && self.drawing {
            self.drawing = false;
            return;
        }
        if pressed(Key::Escape) {
            if self.controls {
                self.controls = false;
                return;
            } else if self.demo.is_some() {
                self.demo = None;
                return;
            }
            #[cfg(not(target_arch = "wasm32"))]
            if fullscreen(ctx) {
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if pressed(Key::F11) {
            toggle_fullscreen(ctx);
        }
        if ctx.wants_keyboard_input() {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if pressed(Key::Plus) || pressed(Key::Equals) || pressed(Key::Minus) {
            self.width =
                (self.width + if pressed(Key::Minus) { -100. } else { 100. }).clamp(900., 3600.);
            self.resize(ctx);
        }
        if let Some(player) = &mut self.demo {
            if pressed(Key::Space) {
                player.pause(!player.paused());
            }
            if pressed(Key::ArrowLeft) || pressed(Key::ArrowRight) {
                player.seek(player.seconds() + if pressed(Key::ArrowLeft) { -5. } else { 5. });
            }
            return;
        }
        if pressed(Key::B) {
            self.platform.mode = if self.platform.mode == Mode::Blank {
                Mode::Service
            } else {
                Mode::Blank
            };
        }
        if self.platform.has_scroll() {
            if pressed(Key::Space) {
                self.platform.toggle_scroll();
            }
            return;
        }
        if self.platform.showing_custom_text() || !self.platform.source.is_loop() {
            return;
        }
        if pressed(Key::Space) {
            self.platform.schedule.paused = !self.platform.schedule.paused;
        }
        if pressed(Key::N) {
            self.platform.next(1);
        }
        if pressed(Key::A)
            && let Some(p) = self.platform.schedule.active().phrase(&self.platform.bank)
        {
            self.announce(p);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn fullscreen(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
}

#[cfg(not(target_arch = "wasm32"))]
fn toggle_fullscreen(ctx: &egui::Context) {
    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!fullscreen(ctx)));
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f64();
        self.last = now;
        if let Some(audio) = &self.audio {
            match audio.finished() {
                Ok(true) => self.audio = None,
                Ok(false) => {}
                Err(error) => self.audio_failed(error),
            }
        }
        self.clock.advance(dt);
        // Don't replay hours of controller activity when a hidden tab wakes up.
        #[cfg(target_arch = "wasm32")]
        let dt = dt.min(1.);
        if let Some(player) = &mut self.demo {
            player.advance(dt);
            if player.finished() {
                self.demo = None;
            }
        }
        if (self.demo.is_none() || !self.platform.source.is_loop())
            && let Some(recording) = self.platform.advance(dt)
        {
            self.play(recording);
        }
        while let Some(reply) = self.platform.take_reply() {
            self.platform.serial.reply(&reply);
            #[cfg(not(target_arch = "wasm32"))]
            commands::print_reply(reply);
        }
        self.handle_input(ctx);
        if !self.confirm_reset {
            self.keys(ctx);
        }
        if self.controls || self.platform.mode != Mode::Artwork {
            self.drawing = false;
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::BLACK))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let mut appearance = self.appearance;
                let display = if let Some(player) = &self.demo {
                    if appearance.layout != face::Layout::NoClock {
                        appearance.layout = face::Layout::Right;
                    }
                    appearance.info_left = true;
                    appearance.track = 1;
                    player.display().cloned().unwrap_or_default()
                } else {
                    if let Some(track) = self.live_track() {
                        appearance.track = track;
                    }
                    self.platform.frame()
                };
                self.face.paint(
                    ui.painter(),
                    rect,
                    appearance,
                    self.clock_seconds() / 60,
                    &display,
                );
                let response =
                    ui.interact(rect, ui.id().with("face"), egui::Sense::click_and_drag());
                if self.drawing
                    && let Some(point) = response
                        .hover_pos()
                        .or_else(|| response.interact_pointer_pos())
                    && let Some((x, row, mask)) =
                        self.appearance
                            .hit(rect, point, ctx.input(|i| i.modifiers.shift))
                {
                    ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                    let column = self.platform.art.column(x, row);
                    if response.clicked() || ctx.input(|i| i.pointer.primary_down()) {
                        *column |= mask;
                    } else if response.secondary_clicked()
                        || ctx.input(|i| i.pointer.secondary_down())
                    {
                        *column &= !mask;
                    }
                    return;
                }
                #[cfg(not(target_arch = "wasm32"))]
                if response.drag_started_by(egui::PointerButton::Primary) && !fullscreen(ctx) {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                if response.clicked() || response.secondary_clicked() {
                    if !self.controls
                        && self.demo.is_none()
                        && let Some(p) = response.interact_pointer_pos()
                        && self.appearance.on_clock(rect, p)
                    {
                        self.tab = Tab::Clock;
                    }
                    self.controls = !self.controls;
                }
                if self.demo.is_none()
                    && let Some(seconds) = self.platform.modem_wait_seconds()
                {
                    controls::modem_wait(ctx, seconds);
                }
                if self.controls {
                    self.overlay(ctx);
                }
            });
        let speech = self.speech_status();
        if let Some(request) = self.monitor.show(ctx, &mut self.platform, speech) {
            self.send_serial(request);
        }
        if self.confirm_reset && self.reset_dialog(ctx) {
            self.full_reset(ctx);
            if self.persist
                && let Some(storage) = frame.storage_mut()
            {
                self.save(storage);
                storage.flush();
            }
        }
        if self.demo.is_some() {
            ctx.request_repaint_after(Duration::from_millis(16));
            return;
        }
        let ms = if self.platform.moving()
            || (self.platform.source.is_loop() && self.platform.schedule.speed > 1.)
            || self.controls
        {
            60
        } else if !self.platform.source.is_loop()
            || self.platform.remaining < 60.
            || self.audio.is_some()
            || matches!(self.clock,Clock::Manual{speed,..} if speed>60.)
        {
            100
        } else {
            500
        };
        let delay = self.platform.wake_after().min(ms as f64 / 1000.);
        ctx.request_repaint_after(Duration::from_secs_f64(delay));
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if self.persist {
            eframe::set_value(
                storage,
                SETTINGS_KEY,
                &Settings {
                    schedule: self.platform.schedule.clone(),
                    appearance: self.appearance,
                    volume: self.volume,
                    draft: self.draft.clone(),
                    #[cfg(not(target_arch = "wasm32"))]
                    demo_path: self.demo_path.clone(),
                },
            );
        }
    }

    fn persist_egui_memory(&self) -> bool {
        false
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1).peekable();
    let persist = args.len() == 0;
    let mut width = DEFAULT_WIDTH;
    let mut fullscreen = false;
    let mut controls = false;
    let mut stdin = false;
    let mut queue = vec![];
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} requires a value"));
        match arg.as_str() {
            "--help" | "-h" => {
                println!("{}", commands::HELP);
                return Ok(());
            }
            "--export-audio" => {
                let path = value()?;
                let dir = Path::new(&path);
                std::fs::create_dir_all(dir)?;
                for phrase in PHRASES {
                    if dir.join(format!("{}.wav", phrase.code)).exists() {
                        return Err(format!("{}.wav already exists in {path}", phrase.code).into());
                    }
                }
                for phrase in PHRASES {
                    phrase.export(dir)?;
                }
                return Ok(());
            }
            "--probe" => {
                if std::env::args().len() != 2 {
                    return Err("Use --probe alone and supply commands on stdin".into());
                }
                return match machine::probe::run(
                    std::io::stdin().lock(),
                    &mut std::io::stdout().lock(),
                ) {
                    Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => {
                        Err(error.into())
                    }
                    _ => Ok(()),
                };
            }
            "--encode-image" => {
                let image = machine::Display::from_png(Path::new(&value()?), false)?;
                print!("{}", image.packet_script());
                return Ok(());
            }
            "--stdin" => stdin = true,
            "--read" | "--diagnostics" => queue.push(commands::parse(&arg[2..])?),
            "--live" | "--live-two" | "--now-playing" | "--mpris" => {
                let name = args.next_if(|s| !s.starts_with('-')).unwrap_or_default();
                queue.push(commands::parse(&format!("{} {name}", &arg[2..]))?);
            }
            "--demo" => {
                let path = args.next_if(|s| !s.starts_with('-')).map(PathBuf::from);
                queue.push(Command::Demo(path));
            }
            "--width" => width = value()?.parse::<u16>()?.clamp(900, 3600) as f32,
            "--fullscreen" => fullscreen = true,
            "--controls" => controls = true,
            "--show"
            | "--text"
            | "--clock"
            | "--say"
            | "--image"
            | "--packet"
            | "--scroll"
            | "--modem-scroll"
            | "--modem-scroll-fine"
            | "--modem-image"
            | "--side"
            | "--gsp" => queue.push(commands::parse(&format!("{} {}", &arg[2..], value()?))?),
            _ => return Err(format!("Unknown option {arg}. See --help.").into()),
        }
    }
    let viewport = egui::ViewportBuilder::default()
        .with_app_id(env!("CARGO_PKG_NAME"))
        .with_decorations(false)
        .with_min_inner_size([900., 204.])
        .with_inner_size([width, width / Appearance::default().aspect()])
        .with_fullscreen(fullscreen);
    // Keep the system icon instead of replacing it with the egui logo in the Dock.
    #[cfg(target_os = "macos")]
    let viewport = viewport.with_icon(egui::IconData::default());
    let opts = eframe::NativeOptions {
        viewport,
        persist_window: false,
        centered: true,
        ..Default::default()
    };
    let result = eframe::run_native(
        "Laiturinäyttö",
        opts,
        Box::new(move |cc| {
            let ctx = &cc.egui_ctx;
            let mut app = App::from_context(cc, persist);
            app.input = stdin.then(|| commands::stdin(ctx.clone()));
            app.controls = controls;
            app.width = width;
            if !fullscreen && app.appearance.layout == face::Layout::NoClock {
                app.resize(ctx);
            }
            for cmd in queue {
                if let Command::Demo(path) = cmd {
                    app.play_demo(path)?;
                } else {
                    app.execute(ctx, cmd);
                }
            }
            Ok(Box::new(app))
        }),
    );
    audio::shutdown();
    result?;
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn switching_between_text_commands_preserves_the_original_service() {
        let ctx = egui::Context::default();
        let mut app = App::new(Settings::default(), false);
        app.execute(&ctx, commands::parse("show 12 3:15 6").unwrap());
        app.platform.advance(3.);
        let service = app.platform.frame();
        assert_ne!(service, machine::Display::default());
        let schedule = app.platform.schedule.list.clone();
        app.execute(&ctx, commands::parse("scroll Helsinki|Kamppi").unwrap());
        assert!(app.tab == Tab::SmoothScroll && app.platform.moving());
        assert_eq!(app.platform.frame().info, [0; 48]);
        app.platform.advance(4.);
        app.execute(&ctx, commands::parse("text Upper|Lower").unwrap());
        assert!(app.tab == Tab::Text && app.platform.mode == Mode::Direct);
        assert_eq!(app.draft.lines, ["Upper", "Lower"]);
        assert_eq!(app.platform.frame(), machine::Display::default());
        app.platform.advance(4.);
        assert!(app.platform.frame().lines.iter().all(|row| *row != [0; 96]));
        app.show_service();
        assert!(!app.platform.has_scroll());
        assert!(app.platform.schedule.list == schedule);
        assert_eq!(app.platform.remaining, 192.);
        assert_eq!(app.platform.frame(), service);
    }

    #[test]
    fn full_reset_reboots_with_defaults_and_clears_temporary_records() {
        let ctx = egui::Context::default();
        let mut app = App::new(Settings::default(), false);
        let recall = || commands::parse("packet 0200400E000050000000").unwrap();
        app.execute(&ctx, recall());
        app.platform.advance(2.);
        let original = app.platform.frame();
        app.execute(&ctx, commands::parse("packet 1B00450DHello").unwrap());
        app.execute(&ctx, recall());
        app.platform.advance(4.);
        assert_ne!(app.platform.frame(), original);

        app.execute(&ctx, commands::parse("text Test|Test").unwrap());
        app.execute(&ctx, commands::parse("clock 12:34").unwrap());
        app.platform.schedule.paused = true;
        app.platform.art.info[0] = 1;
        app.appearance.layout = face::Layout::NoClock;
        app.volume = 0.;
        app.full_reset(&ctx);

        let defaults = Settings::default();
        assert!(!app.persist);
        assert!(app.clock == Clock::System);
        assert!(app.appearance == defaults.appearance);
        assert!(app.draft == defaults.draft);
        assert_eq!(app.volume, defaults.volume);
        assert_eq!(app.platform.art, machine::Display::default());
        assert!(app.platform.mode == Mode::Boot(0.));
        app.platform.advance(machine::Machine::boot_duration());
        assert!(app.platform.mode == Mode::Service);
        assert!(app.platform.schedule.list == defaults.schedule.list);
        assert!(!app.platform.schedule.paused);
        app.execute(&ctx, recall());
        app.platform.advance(2.);
        assert_eq!(app.platform.frame(), original);
    }
}
