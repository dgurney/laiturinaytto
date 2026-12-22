//! SDL3 playback on the default output device, adapted from Eighty Shields.
use sdl3_sys::{
    audio::*,
    error::SDL_GetError,
    init::{SDL_INIT_AUDIO, SDL_InitSubSystem, SDL_Quit, SDL_WasInit},
};
use std::{
    cell::UnsafeCell,
    ffi::{CStr, c_int, c_void},
    ptr::{self, NonNull},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};

fn error() -> String {
    // SAFETY: SDL owns the calling thread's NUL-terminated error message.
    unsafe { CStr::from_ptr(SDL_GetError()) }
        .to_string_lossy()
        .into_owned()
}

struct Stream(NonNull<SDL_AudioStream>);

// SAFETY: SDL allows the paused stream to be transferred or destroyed on either thread.
unsafe impl Send for Stream {}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: we own the stream. Destruction stops callbacks and closes the device.
        unsafe { SDL_DestroyAudioStream(self.0.as_ptr()) };
    }
}

// A busy PipeWire device can block SDL_OpenAudioDeviceStream indefinitely.
static OPENING: AtomicBool = AtomicBool::new(false);

impl Stream {
    fn open(rate: u32) -> Result<Self, String> {
        if OPENING.load(Ordering::Acquire) {
            return Err("The audio device is still opening".into());
        }
        // SAFETY: the UI thread initializes SDL once, on first playback.
        unsafe {
            if SDL_WasInit(SDL_INIT_AUDIO) == 0 && !SDL_InitSubSystem(SDL_INIT_AUDIO) {
                return Err(error());
            }
        }

        let (sender, receiver) = mpsc::sync_channel(0);
        OPENING.store(true, Ordering::Release);
        let worker = std::thread::Builder::new().spawn(move || {
            let spec = SDL_AudioSpec {
                format: SDL_AUDIO_S16,
                channels: 1,
                freq: rate as c_int,
            };
            // SAFETY: SDL reads the spec during the call and starts paused.
            let stream = unsafe {
                SDL_OpenAudioDeviceStream(
                    SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK,
                    &spec,
                    None,
                    ptr::null_mut(),
                )
            };
            // Drop a late stream before allowing another open.
            drop(sender.send(NonNull::new(stream).map(Stream).ok_or_else(error)));
            OPENING.store(false, Ordering::Release);
        });
        let worker = worker.map_err(|err| {
            OPENING.store(false, Ordering::Release);
            err.to_string()
        })?;
        match receiver.recv_timeout(Duration::from_secs(2)) {
            Ok(result) => {
                // An immediate replay must see OPENING cleared.
                let _ = worker.join();
                result
            }
            Err(RecvTimeoutError::Timeout) => Err("Audio device did not open within 2 s".into()),
            Err(RecvTimeoutError::Disconnected) => Err("Audio device worker stopped".into()),
        }
    }
}

pub fn shutdown() {
    // SAFETY: called on the main thread after the UI and streams are gone.
    // A timed-out open can still hold SDL's device lock until process exit.
    if !OPENING.load(Ordering::Acquire) {
        unsafe { SDL_Quit() };
    }
}

type Fill = Box<dyn FnMut(&mut [i16]) + Send>;

pub struct Device {
    // Drop the stream before freeing its callback.
    stream: Stream,
    fill: Box<UnsafeCell<Fill>>,
}

unsafe extern "C" fn pull(
    user: *mut c_void,
    stream: *mut SDL_AudioStream,
    additional: c_int,
    _: c_int,
) {
    // SAFETY: SDL serializes callbacks. Device keeps the boxed fill alive.
    let fill = unsafe { &mut *user.cast::<Fill>() };
    let mut buffer = [0i16; 1024];
    let mut remaining = additional as usize / size_of::<i16>();
    while remaining > 0 {
        let n = remaining.min(buffer.len());
        let samples = &mut buffer[..n];
        fill(samples);
        // SAFETY: SDL copies the samples before returning.
        if !unsafe {
            SDL_PutAudioStreamData(
                stream,
                samples.as_ptr().cast(),
                size_of_val(samples) as c_int,
            )
        } {
            break;
        }
        remaining -= n;
    }
}

impl Device {
    pub fn play(rate: u32, volume: f32, pcm: Vec<i16>) -> Result<Self, String> {
        let mut samples = pcm.into_iter();
        Self::start(rate, volume, move |output| {
            for s in output {
                *s = samples.next().unwrap_or_default();
            }
        })
    }

    pub fn start(
        rate: u32,
        volume: f32,
        fill: impl FnMut(&mut [i16]) + Send + 'static,
    ) -> Result<Self, String> {
        let device = Self::attach(Stream::open(rate)?, volume, Box::new(fill))?;
        // SAFETY: the device owns the paused stream and its callback.
        if !unsafe { SDL_ResumeAudioStreamDevice(device.stream.0.as_ptr()) } {
            return Err(error());
        }
        Ok(device)
    }

    fn attach(stream: Stream, volume: f32, fill: Fill) -> Result<Self, String> {
        let device = Self {
            stream,
            fill: Box::new(UnsafeCell::new(fill)),
        };
        device.set_volume(volume)?;
        // SAFETY: the callback's address stays fixed until the stream is destroyed.
        if !unsafe {
            SDL_SetAudioStreamGetCallback(
                device.stream.0.as_ptr(),
                Some(pull),
                device.fill.get().cast(),
            )
        } {
            return Err(error());
        }
        Ok(device)
    }

    pub fn set_volume(&self, volume: f32) -> Result<(), String> {
        // SAFETY: SDL synchronizes gain changes with playback on this live stream.
        if unsafe { SDL_SetAudioStreamGain(self.stream.0.as_ptr(), volume) } {
            Ok(())
        } else {
            Err(error())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_stream_preserves_samples_across_chunks_and_applies_volume() {
        let spec = SDL_AudioSpec {
            format: SDL_AUDIO_S16,
            channels: 1,
            freq: 8000,
        };
        // SAFETY: an unbound stream copies both specs and needs no audio device.
        let raw = unsafe { SDL_CreateAudioStream(&spec, &spec) };
        let stream = Stream(NonNull::new(raw).unwrap());
        let mut next = 0i16;
        let fill = move |samples: &mut [i16]| {
            for sample in samples {
                *sample = next;
                next += 1;
            }
        };
        let device = Device::attach(stream, 1., Box::new(fill)).unwrap();
        let read = || {
            let mut output = [-1i16; 2051];
            let size = size_of_val(&output) as c_int;
            // SAFETY: the stream is alive and output has room for size bytes.
            let count = unsafe { SDL_GetAudioStreamData(raw, output.as_mut_ptr().cast(), size) };
            assert_eq!(count, size);
            output
        };
        assert_eq!(read(), std::array::from_fn(|i| i as i16));
        device.set_volume(0.).unwrap();
        assert_eq!(read(), [0; 2051]);
        device.set_volume(1.).unwrap();
        assert_eq!(read()[0], 4102);
    }
}
