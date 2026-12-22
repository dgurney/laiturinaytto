//! Static artwork and direct electrode access for animations.
use crate::machine::Display;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

// A full square on each of the eight rows of a column.
pub const CELLS: [u32; 8] = [
    0x070, 0x08c, 0x302, 0xc01, 0x601000, 0x106000, 0x098000, 0x060000,
];

impl Display {
    pub fn column(&mut self, x: usize, row: usize) -> &mut u32 {
        if x < 96 {
            &mut self.lines[row][x]
        } else {
            &mut self.info[row * 24 + x - 96]
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_png(path: &Path, info_left: bool) -> image::ImageResult<Self> {
        Ok(Self::from_image(image::open(path)?, info_left))
    }

    pub fn from_image(image: image::DynamicImage, info_left: bool) -> Self {
        let gray = image
            .resize_exact(120, 16, image::imageops::FilterType::Triangle)
            .into_luma_alpha8();
        let mut frame = Self::default();
        for (x, y, color) in gray.enumerate_pixels() {
            if color[0] < 128 && color[1] >= 128 {
                let col = if info_left { (x + 96) % 120 } else { x };
                *frame.column(col as usize, y as usize / 8) |= CELLS[y as usize % 8];
            }
        }
        frame
    }

    /// sooda's unpadded wire order for the two lines and the paired auxiliary modules.
    #[cfg(any(test, not(target_arch = "wasm32")))]
    pub fn from_bits(text: &str) -> Result<Self, String> {
        if text.len() != 5520 || !text.bytes().all(|b| matches!(b, b'0' | b'1')) {
            return Err("A frame must contain 5520 binary digits".into());
        }
        let mut frame = Self::default();
        let mut data = text.bytes().map(|b| u32::from(b - b'0'));
        for row in frame
            .lines
            .iter_mut()
            .map(|r| r.as_mut_slice())
            .chain([&mut frame.info[..]])
        {
            for word in row.iter_mut().rev() {
                for b in 0..12 {
                    *word |= data.next().unwrap() << b;
                }
            }
            for word in row {
                for b in 12..23 {
                    *word |= data.next().unwrap() << b;
                }
            }
        }
        Ok(frame)
    }

    pub fn bits(&self) -> String {
        let mut text = String::with_capacity(5520);
        for row in self
            .lines
            .iter()
            .map(|r| r.as_slice())
            .chain([&self.info[..]])
        {
            let upper = row
                .iter()
                .rev()
                .flat_map(|x| (0..12).map(move |b| (x >> b) & 1));
            let lower = row.iter().flat_map(|x| (12..23).map(move |b| (x >> b) & 1));
            text.extend(
                upper
                    .chain(lower)
                    .map(|bit| if bit == 0 { '0' } else { '1' }),
            );
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pixel_groups_partition_the_column() {
        assert_eq!(CELLS.iter().sum::<u32>(), 0x7fffff);
        assert_eq!(CELLS.iter().fold(0, |mask, c| mask | c), 0x7fffff);
    }

    #[test]
    fn dropped_image_follows_the_minutes_panel() {
        let mut pixels = image::GrayAlphaImage::new(120, 16);
        pixels.put_pixel(0, 0, image::LumaA([0, 255]));
        pixels.put_pixel(119, 15, image::LumaA([0, 255]));
        let image = image::DynamicImage::ImageLumaA8(pixels);
        let mut right = Display::default();
        right.lines[0][0] = CELLS[0];
        right.info[47] = CELLS[7];
        assert_eq!(Display::from_image(image.clone(), false), right);

        let mut left = Display::default();
        left.info[0] = CELLS[0];
        left.lines[1][95] = CELLS[7];
        assert_eq!(Display::from_image(image, true), left);
    }

    #[test]
    fn wire_roundtrip() {
        let mut machine = crate::machine::Machine::boot();
        let frame = machine.departure(26, 3, 5);
        assert_eq!(Display::from_bits(&frame.bits()).unwrap(), frame);
        assert!(Display::from_bits("1010").is_err());
    }
}
