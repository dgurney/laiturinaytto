//! Web Audio renders the queued mono samples at the device's output rate.
use std::cell::OnceCell;
use wasm_bindgen::prelude::*;
use web_sys::{AudioContext, AudioContextState, AudioScheduledSourceNode, GainNode};

thread_local! {
    static CONTEXT: OnceCell<AudioContext> = const { OnceCell::new() };
}

#[wasm_bindgen]
pub fn audio_context() -> Result<AudioContext, JsValue> {
    CONTEXT.with(|slot| {
        if let Some(context) = slot.get() {
            return Ok(context.clone());
        }
        let context = AudioContext::new()?;
        Ok(slot.get_or_init(|| context).clone())
    })
}

pub struct Device {
    context: AudioContext,
    gain: GainNode,
    sources: Vec<(f64, AudioScheduledSourceNode)>,
}

fn error(value: JsValue) -> String {
    format!("{value:?}")
}

impl Device {
    pub fn new(volume: f32) -> Result<Self, String> {
        let context = audio_context().map_err(error)?;
        let gain = context.create_gain().map_err(error)?;
        gain.gain().set_value(volume);
        gain.connect_with_audio_node(&context.destination())
            .map_err(error)?;
        Ok(Self {
            context,
            gain,
            sources: Vec::new(),
        })
    }

    pub fn play(rate: u32, volume: f32, pcm: Vec<i16>) -> Result<Self, String> {
        let mut device = Self::new(volume)?;
        let samples: Vec<_> = pcm.into_iter().map(|s| f32::from(s) / 32768.).collect();
        device.queue(rate, &samples).map_err(error)?;
        Ok(device)
    }

    pub fn is_running(&self) -> bool {
        self.context.state() == AudioContextState::Running
    }

    pub fn set_volume(&self, volume: f32) -> Result<(), String> {
        self.gain.gain().set_value(volume);
        Ok(())
    }

    pub fn remaining(&self) -> f64 {
        self.sources
            .last()
            .map_or(0., |(end, _)| (end - self.context.current_time()).max(0.))
    }

    pub fn queue(&mut self, rate: u32, samples: &[f32]) -> Result<(), JsValue> {
        let buffer = self
            .context
            .create_buffer(1, samples.len() as u32, rate as f32)?;
        buffer.copy_to_channel(samples, 0)?;
        let source = self.context.create_buffer_source()?;
        source.set_buffer(Some(&buffer));
        source.connect_with_audio_node(&self.gain)?;
        let now = self.context.current_time();
        self.sources.retain(|(end, _)| *end > now);
        let start = self.sources.last().map_or(now, |(end, _)| *end);
        source.start_with_when(start)?;
        self.sources
            .push((start + buffer.duration(), source.into()));
        Ok(())
    }

    pub fn clear(&mut self) {
        for (_, source) in self.sources.drain(..) {
            let _ = source.stop();
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.clear();
        let _ = self.gain.disconnect();
    }
}
