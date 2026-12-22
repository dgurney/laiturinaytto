use super::{DURATION, FRAMES, Firmware, Frame, RATE, SAMPLES, Teensy};
use crate::{audio::Device, machine::Display};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
};

// One writer runs the AVR ahead of playback. The audio callback never waits
// on the emulator, and the UI reads the LCDs at the same sample position.
struct Timeline {
    frames: Box<[OnceLock<Frame>]>,
    position: AtomicUsize,
    paused: AtomicBool,
}

impl Timeline {
    fn new(firmware: Firmware) -> Arc<Self> {
        let timeline = Arc::new(Self {
            frames: (0..FRAMES).map(|_| OnceLock::new()).collect(),
            position: AtomicUsize::new(0),
            paused: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&timeline);
        std::thread::spawn(move || {
            let mut board = Teensy::new(firmware);
            for index in 0..FRAMES {
                let Some(timeline) = weak.upgrade() else {
                    break;
                };
                timeline.frames[index].get_or_init(|| board.frame());
            }
        });
        timeline
    }

    fn advance(&self, count: usize, mut output: impl FnMut(&[u8])) {
        if self.paused.load(Relaxed) {
            return;
        }
        let start = self.position.load(Relaxed);
        let mut at = start;
        let end = (at + count).min(self.frames.len() * SAMPLES);
        while at < end {
            let Some(frame) = self.frames[at / SAMPLES].get() else {
                break;
            };
            let offset = at % SAMPLES;
            let n = (SAMPLES - offset).min(end - at);
            output(&frame.samples[offset..offset + n]);
            at += n;
        }
        // A seek from the UI takes precedence over this callback.
        let _ = self.position.compare_exchange(start, at, Relaxed, Relaxed);
    }

    fn fill_audio(&self, buffer: &mut [i16]) {
        let mut offset = 0;
        self.advance(buffer.len(), |samples| {
            for &sample in samples {
                buffer[offset] = (i16::from(sample) - 128) << 8;
                offset += 1;
            }
        });
        buffer[offset..].fill(0);
    }
}

pub struct Player {
    timeline: Arc<Timeline>,
    pub audio: Result<Device, String>,
}

impl Player {
    pub fn new(firmware: Firmware, volume: f32) -> Self {
        let timeline = Timeline::new(firmware);
        let source = timeline.clone();
        let audio = Device::start(RATE as u32, volume, move |output| source.fill_audio(output));
        if let Err(error) = &audio {
            eprintln!("Playing demo without audio ({error})");
        }
        Self { timeline, audio }
    }

    pub fn paused(&self) -> bool {
        self.timeline.paused.load(Relaxed)
    }

    pub fn pause(&self, paused: bool) {
        self.timeline.paused.store(paused, Relaxed);
    }

    pub fn restart(&self) {
        self.seek(0.);
        self.pause(false);
    }

    pub fn seconds(&self) -> f64 {
        self.timeline.position.load(Relaxed) as f64 / RATE as f64
    }

    pub fn seek(&self, seconds: f64) {
        let position = (seconds * RATE as f64) as usize;
        self.timeline
            .position
            .store(position.min(DURATION * RATE - 1), Relaxed);
    }

    pub fn display(&self) -> Option<&Display> {
        let i = self.timeline.position.load(Relaxed) / SAMPLES;
        Some(&self.timeline.frames.get(i)?.get()?.display)
    }

    pub fn advance(&self, dt: f64) {
        if self.audio.is_err() {
            self.timeline
                .advance((dt * RATE as f64).round() as usize, |_| {});
        }
    }

    pub fn finished(&self) -> bool {
        self.timeline.position.load(Relaxed) >= DURATION * RATE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_and_display_share_one_position_even_when_buffering() {
        let timeline = Arc::new(Timeline {
            frames: vec![OnceLock::new(), OnceLock::new(), OnceLock::new()].into_boxed_slice(),
            position: AtomicUsize::new(SAMPLES - 1),
            paused: AtomicBool::new(false),
        });
        let player = Player {
            timeline: timeline.clone(),
            audio: Err("No audio device".into()),
        };
        for (index, sample) in [0, 255].into_iter().enumerate() {
            timeline.frames[index].get_or_init(|| Frame {
                samples: [sample; SAMPLES],
                display: Display::default(),
            });
        }
        let mut buffer = [1; SAMPLES + 2];
        timeline.fill_audio(&mut buffer);
        assert_eq!(buffer[0], i16::MIN);
        assert_eq!(buffer[1..=SAMPLES], [32512; SAMPLES]);
        assert_eq!(buffer[SAMPLES + 1], 0);
        assert_eq!(timeline.position.load(Relaxed), 2 * SAMPLES);
        assert!(player.display().is_none());
        player.pause(true);
        player.seek(0.);
        assert!(player.display().is_some());
        timeline.fill_audio(&mut buffer);
        assert_eq!(buffer, [0; SAMPLES + 2]);
        assert_eq!(player.seconds(), 0.);
        player.restart();
        player.advance(0.1);
        assert_eq!(player.seconds(), 0.04);
    }
}
