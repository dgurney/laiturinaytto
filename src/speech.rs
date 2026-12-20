//! GSP-AS85 phrase directory and bit-reversed G.711 μ-law recordings.
pub mod gsp;

use miniaudio::{Device, DeviceConfig, DeviceType, Format};
use std::{
    path::Path,
    time::{Duration, Instant},
};

const BANKS: [&[u8; 65536]; 5] = [
    include_bytes!("../roms/gspbox/eprom1.bin"),
    include_bytes!("../roms/gspbox/eprom2.bin"),
    include_bytes!("../roms/gspbox/eprom3.bin"),
    include_bytes!("../roms/gspbox/eprom4.bin"),
    include_bytes!("../roms/gspbox/eprom5.bin"),
];
pub const RATE: u32 = 8000;
pub fn version() -> &'static str {
    std::str::from_utf8(&gsp::MCU[0xf00..0xf0e]).unwrap()
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Phrase {
    pub code: &'static str,
    pub name: &'static str,
    pub message: u8,
}

pub const PHRASES: [Phrase; 6] = [
    Phrase {
        code: "RL",
        name: "Ruoholahti",
        message: 11,
    },
    Phrase {
        code: "KP",
        name: "Kamppi",
        message: 12,
    },
    Phrase {
        code: "IK",
        name: "Itäkeskus",
        message: 20,
    },
    Phrase {
        code: "MM",
        name: "Mellunmäki",
        message: 23,
    },
    Phrase {
        code: "VS",
        name: "Vuosaari",
        message: 26,
    },
    Phrase {
        code: "S1",
        name: "Ei matkustajille",
        message: 3,
    },
];

fn decode(byte: u8) -> i16 {
    let v = !byte.reverse_bits();
    let magnitude = ((i32::from(v & 15) * 8 + 132) << ((v >> 4) & 7)) - 132;
    if v & 128 != 0 {
        -magnitude as i16
    } else {
        magnitude as i16
    }
}

impl Phrase {
    pub fn for_message(number: u8) -> Option<Self> {
        PHRASES
            .iter()
            .copied()
            .find(|p| p.message == number || (number == 1 && p.message == 11))
    }

    fn descriptor(self) -> usize {
        let rom = BANKS[0];
        let entry = rom[0x1bb..0x209]
            .as_chunks::<13>()
            .0
            .iter()
            .find(|bytes| &bytes[..2] == self.code.as_bytes())
            .unwrap();
        usize::from(u16::from_be_bytes([entry[7], entry[8]]) & 0x7fff)
    }

    fn pcm(self) -> Vec<i16> {
        let rom = BANKS[0];
        let offset = self.descriptor();
        let mut addr =
            u32::from_be_bytes([0, rom[offset + 5], rom[offset + 6], rom[offset + 7]]) as usize;
        let mut samples = Vec::new();
        loop {
            // The first 256 bytes of each 32 KiB page belong to the controller.
            if addr.is_multiple_of(0x8000) {
                addr += 256;
            }
            let byte = BANKS[addr >> 16][addr & 0xffff];
            if byte == 0xfe {
                break;
            }
            samples.push(decode(byte));
            addr += 1;
        }
        samples
    }

    pub fn export(self, dir: &Path) -> Result<(), hound::Error> {
        let mut wav = hound::WavWriter::create(
            dir.join(format!("{}.wav", self.code)),
            hound::WavSpec {
                channels: 1,
                sample_rate: RATE,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for sample in self.pcm() {
            wav.write_sample(sample)?;
        }
        wav.finalize()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recording {
    pub code: String,
    pub pcm: Vec<i16>,
}

impl From<Phrase> for Recording {
    fn from(phrase: Phrase) -> Self {
        Self {
            code: phrase.code.into(),
            pcm: phrase.pcm(),
        }
    }
}

pub struct Playback {
    pub code: String,
    device: Device,
    start: Instant,
    length: Duration,
}

impl Playback {
    pub fn start(
        Recording { code, pcm }: Recording,
        volume: f32,
    ) -> Result<Self, miniaudio::Error> {
        let mut cfg = DeviceConfig::new(DeviceType::Playback);
        cfg.playback_mut().set_format(Format::S16);
        cfg.playback_mut().set_channels(1);
        cfg.set_sample_rate(RATE);
        let length = Duration::from_secs_f64(pcm.len() as f64 / RATE as f64);
        let mut samples = pcm.into_iter();
        let mut device = Device::new(None, &cfg)?;
        device.set_data_callback(move |_, output, _| {
            for s in output.as_samples_mut::<i16>() {
                *s = samples.next().unwrap_or_default();
            }
        });
        device.set_master_volume(volume)?;
        device.start()?;
        Ok(Self {
            code,
            device,
            start: Instant::now(),
            length,
        })
    }

    pub fn set_volume(&self, volume: f32) -> Result<(), miniaudio::Error> {
        self.device.set_master_volume(volume)
    }

    pub fn finished(&self) -> bool {
        self.start.elapsed() > self.length + Duration::from_millis(300)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn complete_clips_without_headers() {
        assert_eq!(
            PHRASES.map(|p| p.pcm().len()),
            [39188, 35344, 40956, 35954, 37680, 41090]
        );
        assert_eq!(
            PHRASES.map(|p| p.pcm().iter().map(|v| v.abs()).max().unwrap()),
            [22908, 28028, 25980, 23932, 32124, 27004]
        );
    }
}
