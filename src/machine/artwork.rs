//! Fit artwork and evenly spaced scrolling text to the ROM's T renderer.
use super::{Display, PROGRAM, Packet};

// Stay below the first receive timeout, even at a bad timer phase.
const BUDGET: usize = 72;

fn glyph(byte: u8) -> &'static [u8] {
    let at = 0x6800 + 24 * usize::from(byte);
    &PROGRAM[at..at + 24]
}

/// Pad each of four letters to a six-column pitch. A tab finishes the module.
fn tile(bytes: &[u8], spaced: bool, out: &mut Vec<u8>) -> Option<()> {
    let letters = bytes.trim_ascii_end();
    for (i, &byte) in letters.iter().enumerate() {
        out.push(byte);
        let Some(&next) = letters.get(i + 1) else {
            break;
        };
        let right = (glyph(byte)[1] >> 3) & 7;
        let left = glyph(next)[1] & 7;
        let overlap = right & left != 0;
        let gap = 6 - (glyph(byte)[3] & 15);
        if spaced {
            if gap == 1 + u8::from(overlap) {
                continue;
            }
            if gap == 1 {
                return None;
            }
            out.extend(std::iter::repeat_n(0x1a, usize::from(gap - 1)));
        } else {
            // A space contributes two columns, plus its two natural gaps.
            // SUB removes a gap and 19h forces one after a nonempty right mask.
            let padding: &[u8] = match gap {
                1 if overlap => b"",
                1 => b"\x19",
                2 => b"\x1a \x1a",
                3 if right != 0 => b" \x1a",
                3 if left != 0 => b" ",
                3 => b" \x19",
                4 if left != 0 => b" ",
                4 => b" \x19",
                5 => b"\x1a  \x1a",
                _ => unreachable!(),
            };
            out.extend_from_slice(padding);
        }
    }
    Some(())
}

pub(super) fn fine_window(bytes: &[u8]) -> Packet {
    let encode = |spaced| {
        let mut body = if spaced { b"12000slT" } else { b"120000lT" }.to_vec();
        for module in bytes.trim_ascii_end().chunks(4) {
            tile(module, spaced, &mut body)?;
            body.push(b'\t');
        }
        if body.ends_with(b"\t") {
            body.pop();
        }
        Some(body)
    };
    let normal = encode(false).unwrap();
    let shorter = encode(true).filter(|body| body.len() < normal.len());
    Packet::Write(shorter.unwrap_or(normal))
}

struct Glyph {
    byte: u8,
    left: usize,
    right: usize,
    columns: Vec<u32>,
}

fn alphabet(mask: u16) -> Vec<Glyph> {
    (32..=127u8)
        .filter(|c| mask != 0x1000 || !c.is_ascii_lowercase())
        .map(|byte| {
            let data = glyph(byte);
            let flags = usize::from(data[1]);
            let words = data[4..].as_chunks::<2>().0;
            let mut columns = Vec::new();
            for i in 0..5 {
                let top = u16::from_le_bytes(words[i]);
                if top & mask != 0 {
                    let bottom = u16::from_le_bytes(words[i + 5]);
                    columns.push(u32::from(top & 0xfff) | u32::from(bottom & 0x7ff) << 12);
                }
            }
            Glyph {
                byte,
                left: flags & 7,
                right: (flags >> 3) & 7,
                columns,
            }
        })
        .collect()
}

fn error(want: &[u32], have: &[u32]) -> u32 {
    want.iter()
        .zip(have)
        .map(|(a, b)| (a ^ b).count_ones())
        .sum()
}

#[derive(Default)]
struct Fit {
    errors: u32,
    text: Vec<u8>,
}

impl Fit {
    fn rank(&self) -> (u32, usize) {
        (self.errors, self.text.len())
    }
}

/// For the same column and right edge, keep a longer encoding only if it
/// reduces the error. Later modules share the byte budget.
#[derive(Default)]
struct Choices(Vec<Fit>);

impl Choices {
    fn extend(&mut self, from: &Fit, extra: u32, suffix: &[u8]) {
        let n = from.text.len() + suffix.len();
        let errors = from.errors + extra;
        if n > BUDGET
            || self
                .0
                .iter()
                .any(|f| f.errors <= errors && f.text.len() <= n)
        {
            return;
        }
        self.0.retain(|f| f.errors < errors || f.text.len() < n);
        let mut text = Vec::with_capacity(n);
        text.extend_from_slice(&from.text);
        text.extend_from_slice(suffix);
        self.0.push(Fit { errors, text });
    }
}

fn proportional(row: &[u32], glyphs: &[Glyph]) -> Fit {
    let mut prefixes = Choices(vec![Fit::default()]);
    for (i, panel) in row.as_chunks::<24>().0.iter().enumerate() {
        let separator: &[u8] = if (i + 1) * 24 < row.len() { b"\t" } else { b"" };
        let mut paths: [[Choices; 8]; 25] = Default::default();
        paths[0][0] = std::mem::take(&mut prefixes);
        for x in 0..=24 {
            let rest = &panel[x..];
            let blank = rest.iter().map(|c| c.count_ones()).sum::<u32>();
            for (right, choices) in std::mem::take(&mut paths[x]).into_iter().enumerate() {
                if choices.0.is_empty() {
                    continue;
                }
                for prefix in &choices.0 {
                    prefixes.extend(prefix, blank, separator);
                }
                for glyph in glyphs {
                    // 42A2 tests whether the neighbouring three-bit edge masks overlap.
                    let natural = right & glyph.left != 0;
                    for gap in 0..=usize::from(right != 0) {
                        let width = gap + glyph.columns.len();
                        if width > rest.len() {
                            continue;
                        }
                        let cost = error(&rest[gap..], &glyph.columns)
                            + if gap == 1 { rest[0].count_ones() } else { 0 };
                        let bytes = [if gap == 1 { 0x19 } else { 0x1a }, glyph.byte];
                        for prefix in &choices.0 {
                            // The renderer consumes "/-" as a single marker.
                            let marker = glyph.byte == b'-' && prefix.text.ends_with(b"/");
                            let skip = usize::from((gap == 1) == natural && !marker);
                            paths[x + width][glyph.right].extend(prefix, cost, &bytes[skip..]);
                        }
                    }
                }
            }
        }
    }
    for option in &mut prefixes.0 {
        while option.text.last() == Some(&b'\t') {
            option.text.pop();
        }
    }
    prefixes.0.into_iter().min_by_key(Fit::rank).unwrap()
}

fn fixed(row: &[u32], glyphs: &[Glyph]) -> Fit {
    let mut fit = Fit::default();
    for panel in row.as_chunks::<24>().0 {
        let start = fit.text.len();
        for cell in panel.chunks(5) {
            let (cost, byte) = glyphs
                .iter()
                .filter(|g| g.byte != b'-' || !fit.text.ends_with(b"/"))
                .map(|g| {
                    let mut pixels = [0; 5];
                    pixels[..g.columns.len()].copy_from_slice(&g.columns);
                    (error(cell, &pixels), g.byte)
                })
                .min()
                .unwrap();
            fit.text.push(byte);
            fit.errors += cost;
        }
        // A tab can replace the rest of a partially used module.
        if fit.text.ends_with(b" ") {
            while fit.text.len() > start && fit.text.ends_with(b" ") {
                fit.text.pop();
            }
            fit.text.push(b'\t');
        }
    }
    while fit.text.last() == Some(&b'\t') {
        fit.text.pop();
    }
    fit
}

impl Display {
    pub fn packet_script(&self) -> String {
        let mut script = String::new();
        for packet in self.modem_packets() {
            let Packet::Write(body) = packet else {
                unreachable!()
            };
            script.push_str("packet ");
            script.push_str(std::str::from_utf8(&body).unwrap());
            script.push('\n');
        }
        script
    }

    pub fn modem_packets(&self) -> [Packet; 3] {
        let fixed_font = alphabet(0x1000);
        let narrow = alphabet(0x4000);
        let wide = alphabet(0x2000);
        let rows: [&[u32]; 3] = [&self.lines[0], &self.lines[1], &self.info];
        std::array::from_fn(|i| {
            let row = rows[i];
            let (font, fit) = [
                (b'b', fixed(row, &fixed_font)),
                (b'0', proportional(row, &narrow)),
                (b'n', proportional(row, &wide)),
            ]
            .into_iter()
            .min_by_key(|(_, fit)| fit.rank())
            .unwrap();
            let mut body = b"12000blT".to_vec();
            body[0] += i as u8;
            body[5] = font;
            body.extend(fit.text);
            Packet::Write(body)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::Machine;

    #[test]
    fn six_column_scroll_keeps_each_pair_of_letters_on_pitch() {
        let font = alphabet(0x4000);
        let pairs = (32..=127)
            .flat_map(|a| (32..=127).flat_map(move |b| [a, b]))
            .collect::<Vec<_>>();
        for bytes in pairs.as_chunks::<16>().0 {
            let packet = fine_window(bytes);
            let Packet::Write(body) = &packet else {
                unreachable!()
            };
            assert!(body.len() <= BUDGET + 8);
            let mut display = Machine::boot();
            display.send(packet);
            for (&byte, cell) in bytes
                .iter()
                .zip(display.display().lines[0].as_chunks::<6>().0)
            {
                let columns = &font[usize::from(byte - 32)].columns;
                let mut expected = [0; 6];
                expected[..columns.len()].copy_from_slice(columns);
                assert_eq!(*cell, expected, "glyph {byte} in {bytes:?}");
            }
        }
    }

    #[test]
    fn font_flags_match_the_electrodes_for_every_printable_byte_and_del() {
        for (font, mask) in [('0', 0x4000), ('n', 0x2000), ('b', 0x1000)] {
            for glyph in alphabet(mask) {
                let mut sign = Machine::boot();
                let mut body = format!("12000{font}lT").into_bytes();
                body.push(glyph.byte);
                sign.send(Packet::Write(body));
                let mut expected = [0; 96];
                expected[..glyph.columns.len()].copy_from_slice(&glyph.columns);
                assert_eq!(expected, sign.display().lines[0], "{font} {}", glyph.byte);
            }
        }
    }

    #[test]
    fn predicted_errors_match_latched_electrodes() {
        let mut seed = 1u32;
        for n in 0..15 {
            let row = std::array::from_fn::<_, 96, _>(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                match n % 3 {
                    0 => seed >> 9,
                    1 if seed & 0x1000 != 0 => 0x7fffff,
                    1 => 0,
                    _ => crate::art::CELLS[(seed >> 29) as usize],
                }
            });
            for (font, fit) in [
                ('0', proportional(&row, &alphabet(0x4000))),
                ('n', proportional(&row, &alphabet(0x2000))),
                ('b', fixed(&row, &alphabet(0x1000))),
            ] {
                let mut sign = Machine::boot();
                let text = std::str::from_utf8(&fit.text).unwrap();
                let packet = Packet::parse(&format!("12000{font}lT{text}")).unwrap();
                assert!(fit.text.len() <= BUDGET);
                sign.send(packet);
                assert_eq!(
                    fit.errors,
                    error(&row, &sign.display().lines[0]),
                    "{n} {font} {text:?}"
                );
            }
        }
    }

    #[test]
    fn copy_real_text_and_a_meter_through_the_modem() {
        let mut original = Machine::boot();
        original.text(0, "Café\tÅÄÖ\tABC", '0', 'l');
        original.text(1, "HELLO    WORLD", 'b', 'l');
        original.send(Packet::Write(b"32000blT\t\x7f\x7f\x7f\x7f\x7f".to_vec()));
        let mut copy = Machine::with_speech();
        for packet in original.display().modem_packets() {
            copy.send(packet);
        }
        assert_eq!(original.display(), copy.display());
    }
}
