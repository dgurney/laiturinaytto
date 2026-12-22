use super::{DURATION, FRAMES, Firmware, Frame, RATE, SAMPLES, Teensy};
use crate::{audio::Device, machine::Display};
use web_time::{Duration, Instant};

const FPS: usize = RATE / SAMPLES;
const CHUNK: usize = FPS / 10;

pub struct Player {
    board: Teensy,
    frames: Vec<Frame>,
    position: f64,
    queued: usize,
    paused: bool,
    pub audio: Result<Device, String>,
}

impl Player {
    pub fn new(firmware: Firmware, volume: f32) -> Self {
        Self {
            board: Teensy::new(firmware),
            frames: Vec::with_capacity(FRAMES),
            position: 0.,
            queued: 0,
            paused: false,
            audio: Device::new(volume),
        }
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn pause(&mut self, paused: bool) {
        self.seek(self.position);
        self.paused = paused;
    }

    pub fn restart(&mut self) {
        self.seek(0.);
        self.paused = false;
    }

    pub fn seconds(&self) -> f64 {
        self.position
    }

    pub fn seek(&mut self, seconds: f64) {
        if let Ok(device) = &mut self.audio {
            device.clear();
        }
        self.queued = ((seconds * FPS as f64).round() as usize).min(FRAMES - 1);
        self.position = self.queued as f64 / FPS as f64;
    }

    pub fn display(&self) -> Option<&Display> {
        let index = (self.position * FPS as f64) as usize;
        self.frames.get(index).map(|frame| &frame.display)
    }

    pub fn advance(&mut self, dt: f64) {
        // Work ahead in short slices so even a long seek leaves the UI responsive.
        let start = Instant::now();
        let target = ((self.position as usize + 2) * FPS).min(FRAMES);
        while self.frames.len() < target && start.elapsed() < Duration::from_millis(8) {
            self.frames.push(self.board.frame());
        }
        if self.paused {
            return;
        }
        let Some(device) = self.audio.as_mut().ok().filter(|d| d.is_running()) else {
            // A drop can start the demo before the browser allows audio.
            if let Ok(device) = &mut self.audio {
                device.clear();
            }
            if self.display().is_some() {
                self.position = (self.position + dt).min(self.frames.len() as f64 / FPS as f64);
            }
            self.queued = (self.position * FPS as f64).round() as usize;
            return;
        };

        // Read the LCD at the audio playhead, including after a throttled tab resumes.
        let remaining = device.remaining();
        self.position = self.queued as f64 / FPS as f64 - remaining;
        if remaining < 0.15 && self.queued < FRAMES {
            let end = (self.queued + CHUNK).min(FRAMES);
            if let Some(frames) = self.frames.get(self.queued..end) {
                let samples: Vec<_> = frames
                    .iter()
                    .flat_map(|frame| frame.samples.iter())
                    .map(|&s| f32::from(s) / 128. - 1.)
                    .collect();
                if let Err(error) = device.queue(RATE as u32, &samples) {
                    self.audio = Err(format!("{error:?}"));
                } else {
                    self.queued = end;
                }
            }
        }
    }

    pub fn finished(&self) -> bool {
        self.position >= DURATION as f64
    }
}
