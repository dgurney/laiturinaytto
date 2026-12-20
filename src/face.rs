//! Geometry in front elevation, measured from the Vuosaari platform photograph.
use crate::machine::Display;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, TextureHandle, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

const CLOCK: usize = 454;
const SIGN: usize = 1494;
const JOIN: usize = 8;
const HEIGHT: usize = 444;
const MODULE_X: f32 = 117.;
const MODULE_Y: f32 = 143.;
const STEP_X: f32 = 254.;
const STEP_Y: f32 = 108.;
const PITCH: f32 = 10.2;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Layout {
    #[default]
    Left,
    Right,
    NoClock,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub layout: Layout,
    pub info_left: bool,
    pub track: u8,
    pub light: f32,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            layout: Layout::Left,
            info_left: false,
            track: 0,
            light: 1.,
        }
    }
}

impl Appearance {
    pub fn aspect(&self) -> f32 {
        self.width() as f32 / HEIGHT as f32
    }
    fn width(&self) -> usize {
        if self.layout == Layout::NoClock {
            SIGN
        } else {
            SIGN + JOIN + CLOCK
        }
    }
    fn sign_x(&self) -> usize {
        if self.layout == Layout::Left {
            CLOCK + JOIN
        } else {
            0
        }
    }
    fn clock_x(&self) -> usize {
        if self.layout == Layout::Right {
            SIGN + JOIN
        } else {
            0
        }
    }
}

#[derive(Default)]
pub struct Face {
    housing: Option<(Layout, TextureHandle)>,
    lcd: Option<(Display, TextureHandle)>,
}

struct Canvas<'a> {
    painter: &'a egui::Painter,
    origin: Pos2,
    scale: f32,
}

impl Canvas<'_> {
    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.origin + vec2(x, y) * self.scale
    }

    fn clock(&self, x: f32, minutes: u32) {
        let center = self.at(x + 227., 233.);
        let ink = Color32::from_rgb(35, 34, 32);
        let direction = |turn: f32| vec2((TAU * turn).sin(), -(TAU * turn).cos()) * self.scale;
        for i in 0..60 {
            let v = direction(i as f32 / 60.);
            let (start, width) = if i % 15 == 0 {
                (86., 10.)
            } else if i % 5 == 0 {
                (93., 9.)
            } else {
                (116., 5.)
            };
            self.painter.line_segment(
                [center + v * start, center + v * 126.],
                Stroke::new(width * self.scale, ink),
            );
        }
        let hour = direction(minutes as f32 / 720.);
        let minute = direction(minutes as f32 / 60.);
        for (shift, color) in [
            (vec2(13., 12.), Color32::from_black_alpha(53)),
            (Vec2::ZERO, ink),
        ] {
            let pivot = center + shift * self.scale;
            for (v, width, length, tail) in [(hour, 15., 78., 29.), (minute, 11., 120., 34.)] {
                self.painter.line_segment(
                    [pivot - v * tail, pivot + v * length],
                    Stroke::new(width * self.scale, color),
                );
            }
        }
        self.painter
            .circle_filled(center, 6. * self.scale, Color32::from_rgb(45, 43, 40));
    }
}

// Rasterize one column once. Sampling the combined LCD mask avoids bright
// anti-aliasing seams where two lit electrodes share a diagonal edge.
const COL_W: usize = 20;
const COL_H: usize = 118;
// Stop at the last electrode so filtering can't darken the rim beyond it.
const MODULE_W: usize = 23 * COL_W + 200 * COL_W / 250;
const MODULE_SIZE: Vec2 = vec2(MODULE_W as f32 / COL_W as f32, COL_H as f32 / COL_W as f32);
// Transparent padding keeps mipmap filtering from sampling adjacent modules.
const TILE_W: usize = MODULE_W.next_power_of_two();
const TILE_H: usize = COL_H.next_power_of_two();
const LCD_OPTIONS: egui::TextureOptions = egui::TextureOptions {
    mipmap_mode: Some(egui::TextureFilter::Linear),
    ..egui::TextureOptions::LINEAR
};

fn mask(x: f32, y: f32) -> u32 {
    for (bit, polygon) in ELECTRODES.iter().enumerate() {
        // A ray crossing also handles the concave electrode on the bottom edge.
        let mut inside = false;
        let mut a = *polygon.last().unwrap();
        for &b in *polygon {
            let from = vec2(a.0 as f32, a.1 as f32);
            let edge = vec2(b.0 as f32, b.1 as f32) - from;
            let delta = vec2(x, y) - from;
            let cross = edge.x * delta.y - edge.y * delta.x;
            if cross.abs() < edge.length() * 0.9
                && (0.0..=edge.length_sq()).contains(&delta.dot(edge))
            {
                return 0;
            }
            if (from.y > y) != (b.1 as f32 > y) && (cross > 0.) == (edge.y > 0.) {
                inside = !inside;
            }
            a = b;
        }
        if inside {
            return 1 << bit;
        }
    }
    0
}

fn lcd_image(display: &Display) -> egui::ColorImage {
    static MASKS: std::sync::LazyLock<Vec<[u32; 4]>> = std::sync::LazyLock::new(|| {
        (0..COL_W * COL_H)
            .map(|p| {
                std::array::from_fn(|i| {
                    mask(
                        ((p % COL_W) as f32 + 0.25 + 0.5 * (i % 2) as f32) * 12.5,
                        ((p / COL_W) as f32 + 0.25 + 0.5 * (i / 2) as f32) * 12.5,
                    )
                })
            })
            .collect()
    });
    let mut image = egui::ColorImage::filled([TILE_W * 5, TILE_H * 2], Color32::TRANSPARENT);
    let colors = [0, 64, 127, 191, 255].map(|a| Color32::from_rgba_unmultiplied(25, 26, 23, a));
    for row in 0..2 {
        let columns = display.lines[row]
            .iter()
            .chain(&display.info[row * 24..row * 24 + 24]);
        for (i, &word) in columns.enumerate() {
            if word == 0 {
                continue;
            }
            let x = i / 24 * TILE_W + i % 24 * COL_W;
            for (p, samples) in MASKS.iter().enumerate() {
                let coverage = samples.iter().filter(|&&m| m & word != 0).count();
                image[(x + p % COL_W, row * TILE_H + p / COL_W)] = colors[coverage];
            }
        }
    }
    image
}

impl Appearance {
    pub fn on_clock(&self, rect: Rect, pointer: Pos2) -> bool {
        let scale = (rect.width() / self.width() as f32).min(rect.height() / HEIGHT as f32);
        let x = (self.clock_x() as f32 + CLOCK as f32 * 0.5 - self.width() as f32 * 0.5) * scale;
        self.layout != Layout::NoClock
            && Rect::from_center_size(
                rect.center() + vec2(x, 0.),
                vec2(CLOCK as f32, HEIGHT as f32) * scale,
            )
            .contains(pointer)
    }

    pub fn hit(&self, rect: Rect, pointer: Pos2, fine: bool) -> Option<(usize, usize, u32)> {
        let scale = (rect.width() / self.width() as f32).min(rect.height() / HEIGHT as f32);
        let point =
            (pointer - rect.center()) / scale + vec2(self.width() as f32, HEIGHT as f32) * 0.5;
        let x = point.x - self.sign_x() as f32 - MODULE_X;
        let y = point.y - MODULE_Y;
        if x < 0. || y < 0. || x >= 5. * STEP_X || y >= 2. * STEP_Y {
            return None;
        }
        let u = (x % STEP_X) / PITCH;
        let v = (y % STEP_Y) / PITCH;
        if u >= MODULE_SIZE.x || v >= MODULE_SIZE.y {
            return None;
        }
        let v = v * 250.;
        let col = (x / STEP_X) as usize * 24 + u as usize;
        let col = if self.info_left {
            (col + 96) % 120
        } else {
            col
        };
        let group = if fine {
            mask(u.fract().min(0.795) * 250., v)
        } else {
            let edges = [190., 360., 540., 755., 895., 1110., 1300.];
            crate::art::CELLS[edges.partition_point(|&y| y <= v)]
        };
        Some((col, (y / STEP_Y) as usize, group))
    }
}

impl Face {
    pub fn paint(
        &mut self,
        painter: &egui::Painter,
        rect: Rect,
        style: Appearance,
        minutes: u32,
        display: &Display,
    ) {
        let scale = (rect.width() / style.width() as f32).min(rect.height() / HEIGHT as f32);
        let size = vec2(style.width() as f32, HEIGHT as f32) * scale;
        let area = Rect::from_center_size(rect.center(), size);
        let c = Canvas {
            painter,
            scale,
            origin: area.min,
        };
        if self
            .housing
            .as_ref()
            .is_none_or(|(layout, _)| *layout != style.layout)
        {
            let image = housing(style);
            self.housing = Some((
                style.layout,
                painter
                    .ctx()
                    .load_texture("cabinet", image, egui::TextureOptions::LINEAR),
            ));
        }
        painter.image(
            self.housing.as_ref().unwrap().1.id(),
            area,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
        if style.layout != Layout::NoClock {
            c.clock(style.clock_x() as f32, minutes);
        }
        let x = style.sign_x() as f32;
        let (previous, texture) = self.lcd.get_or_insert_with(|| {
            (
                display.clone(),
                painter
                    .ctx()
                    .load_texture("lcd", lcd_image(display), LCD_OPTIONS),
            )
        });
        if previous != display {
            texture.set(lcd_image(display), LCD_OPTIONS);
            previous.clone_from(display);
        }
        for row in 0..2 {
            let y = MODULE_Y + STEP_Y * row as f32;
            for slot in 0..5 {
                let info = if style.info_left { 0 } else { 4 };
                let module = if slot == info {
                    4
                } else {
                    slot - usize::from(style.info_left)
                };
                let uv = Rect::from_min_size(
                    pos2(module as f32 / 5., row as f32 / 2.),
                    vec2(
                        MODULE_W as f32 / (5 * TILE_W) as f32,
                        COL_H as f32 / (2 * TILE_H) as f32,
                    ),
                );
                let dst = Rect::from_min_size(
                    c.at(x + MODULE_X + STEP_X * slot as f32, y),
                    MODULE_SIZE * PITCH * scale,
                );
                painter.image(texture.id(), dst, uv, Color32::WHITE);
            }
        }
        if style.track != 0 {
            let label = format!("Raide {} Spår", style.track);
            let font = egui::FontId::proportional(58. * scale);
            let p = c.at(x + 57., 366.);
            for offset in [0., 1.5, 3.] {
                painter.text(
                    p + vec2(offset * scale, 0.),
                    egui::Align2::LEFT_CENTER,
                    &label,
                    font.clone(),
                    Color32::from_rgb(223, 67, 30),
                );
            }
        }
        painter.rect_filled(
            area,
            0.,
            Color32::from_black_alpha(((1. - style.light) * 210.) as u8),
        );
    }
}

// Column geometry in driver bit order. Pitch 250, electrode width 200.
// Dimensions follow sooda's measurements of the individual LCD polygons.
const ELECTRODES: [&[(u16, u16)]; 23] = [
    &[(200, 585), (100, 755), (200, 755)],
    &[(200, 360), (100, 360), (200, 510)],
    &[(200, 230), (100, 360), (200, 360)],
    &[(0, 190), (200, 190), (200, 230), (100, 360), (0, 230)],
    &[(200, 0), (100, 0), (200, 150)],
    &[(100, 0), (0, 150), (0, 190), (200, 190), (200, 150)],
    &[(0, 0), (100, 0), (0, 150)],
    &[(0, 230), (100, 360), (0, 360)],
    &[(0, 360), (100, 360), (0, 510)],
    &[(100, 360), (200, 510), (200, 540), (0, 540), (0, 510)],
    &[(0, 540), (200, 540), (200, 585), (100, 755), (0, 585)],
    &[(0, 585), (100, 755), (0, 755)],
    &[(0, 755), (100, 755), (50, 895), (0, 895)],
    &[(0, 895), (50, 895), (0, 1045)],
    &[
        (50, 895),
        (150, 895),
        (200, 1045),
        (200, 1110),
        (0, 1110),
        (0, 1045),
    ],
    &[(0, 1110), (200, 1110), (200, 1140), (100, 1300), (0, 1140)],
    &[(0, 1140), (100, 1300), (0, 1300)],
    &[(0, 1300), (200, 1300), (110, 1430), (0, 1475)],
    &[(200, 1300), (110, 1430), (0, 1475), (200, 1475)],
    &[(200, 1140), (100, 1300), (200, 1300)],
    &[(200, 895), (150, 895), (200, 1045)],
    &[(100, 755), (50, 895), (150, 895)],
    &[(200, 755), (100, 755), (150, 895), (200, 895)],
];

fn housing(style: Appearance) -> egui::ColorImage {
    let width = style.width();
    let mut image = egui::ColorImage::filled([width, HEIGHT], Color32::BLACK);
    let mut seed = 43u32;
    for (i, pixel) in image.pixels.iter_mut().enumerate() {
        let (x, y) = (i % width, i / width);
        let (u, w) = if (style.sign_x()..style.sign_x() + SIGN).contains(&x) {
            (x - style.sign_x(), SIGN)
        } else if (style.clock_x()..style.clock_x() + CLOCK).contains(&x) {
            (x - style.clock_x(), CLOCK)
        } else {
            *pixel = Color32::from_rgb(52, 21, 12);
            continue;
        };
        let mut rgb = panel(u, y, w);
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let grain = ((seed >> 24) as f32 - 127.) * 0.044;
        let glass = x as f32 - y as f32 * 0.58;
        let reflection = beam(glass, 60., 175.) * 10.
            + beam(glass, 770., 480.) * 6.
            + beam(glass, 1280., 86.) * 5.
            + beam(glass, 1560., 330.) * 8.;
        for v in &mut rgb {
            *v += grain + reflection;
        }
        *pixel = Color32::from_rgb(rgb[0] as u8, rgb[1] as u8, rgb[2] as u8);
    }
    image
}

fn beam(x: f32, center: f32, width: f32) -> f32 {
    (1. - (x - center).abs() / width).max(0.)
}

fn panel(x: usize, y: usize, w: usize) -> [f32; 3] {
    let dx = x.min(w - 1 - x);
    let dy = y.min(HEIGHT - 1 - y);
    let edge = dx.min(dy);
    // Enamel lip, gasket, and a graduated dot screen printed on the glass.
    if edge < 5 {
        let red = [82., 182., 236., 194., 96.][edge];
        return [red, red * 0.30, red * 0.11];
    }
    let d = ((dx as f32 - 50.).min(0.)).hypot((dy as f32 - 50.).min(0.));
    let dot = ((x + y) % 6) as f32 - 2.5;
    let cross = ((x + HEIGHT - y) % 6) as f32 - 2.5;
    if d > 17. || dot * dot + cross * cross < (d - 4.) * 0.78 {
        let v = 7. + beam(d, 37., 3.) * 8. + beam(d, 44., 1.) * 20.;
        return [v + 1., v, v + 2.];
    }

    let xf = x as f32;
    let yf = y as f32;
    let side = dx as f32;
    let penumbra = (1. - ((edge as f32 - 31.) / 30.).clamp(0., 1.)).powi(2);
    let mut v = 191. + 13. * yf / 444. - 86. * penumbra;
    let mut warm = 13.;
    if (85..369).contains(&y) {
        let recess = if w == CLOCK { 88 } else { 92 };
        if dx < recess {
            v = 143. + 0.64 * (side - 45.) - 62. * penumbra;
            v -= 38. * beam(yf, 85., 65.);
        } else {
            let light = beam(yf, 101., 45.) + beam(yf, 351., 40.);
            v = 182. + 34. * light - 27. * beam(side, recess as f32, 44.);
            warm = 17. + 27. * light;
            if w == CLOCK {
                v = 222. - 28. * beam(side, 88., 51.) - 43. * beam(yf, 85., 67.);
                warm = 17.;
            } else if (124..326).contains(&y) && dx >= 111 {
                let local_x = ((x - 111) % 254) as f32;
                let local_y = ((y - 124) % 108) as f32;
                let joint = local_x.min(254. - local_x);
                let rim = local_y.min(94. - local_y);
                warm = 12.;
                v = 173. - 32. * beam(joint, 0., 3.) + 17. * beam(local_x, 4., 1.5)
                    - 21. * beam(rim, 0., 2.);
                if rim < 0. {
                    v = 195. - 36. * beam(rim, 0., 4.) - 28. * beam(rim, -14., 4.);
                } else if (5.0..249.0).contains(&local_x) && (18.0..80.0).contains(&local_y) {
                    let shade = beam(local_y, 18., 13.) * 13. + beam(local_x, 5., 24.) * 6.;
                    let tone =
                        114. + 7. * local_y / 80. - shade + ((x - 111) / 254 % 3) as f32 * 1.8;
                    return [tone, tone + 2., tone - 12.];
                } else if (4.0..250.0).contains(&local_x) {
                    v -= 33. * beam(local_y, 17., 3.) - 15. * beam(local_y, 81., 2.);
                }
            } else if (344..361).contains(&y) && (376..412).contains(&dx) {
                v += 25. * beam(yf, 357., 3.) - 39. * beam(yf, 346., 3.);
            }
            v -= 54. * beam(yf, 85., 16.);
            if w == SIGN {
                v -= 22. * beam(yf, 123., 3.) + 25. * beam(yf, 339., 2.);
                v += 14. * beam(yf, 125., 1.5) + 10. * beam(yf, 341., 1.5);
            }
            v -= 40. * beam(side, recess as f32, 2.);
        }
    }
    v -= 33. * beam(yf, 85., 2.) + 17. * beam(yf, 369., 2.);
    v += 4. * (xf * 0.006).sin();
    [v + warm * 0.35, v, v - warm]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn electrodes_and_drawing_agree() {
        for (i, polygon) in ELECTRODES.iter().enumerate() {
            let center = polygon
                .iter()
                .map(|&(x, y)| vec2(x as f32, y as f32))
                .fold(Vec2::ZERO, |a, b| a + b)
                / polygon.len() as f32;
            assert_eq!(mask(center.x, center.y), 1 << i);
            let style = Appearance::default();
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(style.width() as f32, HEIGHT as f32));
            let p = pos2(style.sign_x() as f32 + MODULE_X, MODULE_Y) + center * (PITCH / 250.);
            let (col, row, cell) = style.hit(rect, p, false).unwrap();
            assert_eq!((col, row), (0, 0));
            assert_ne!(cell & (1 << i), 0);
            let left = Appearance {
                info_left: true,
                ..style
            };
            assert_eq!(left.hit(rect, p, true).unwrap(), (96, 0, 1 << i));
        }
    }

    #[test]
    fn last_column_stops_before_the_divider() {
        let style = Appearance {
            layout: Layout::NoClock,
            ..Default::default()
        };
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(SIGN as f32, HEIGHT as f32));
        for row in 0..2 {
            let y = MODULE_Y + row as f32 * STEP_Y + 4.;
            for slot in 0..5 {
                let edge = 360. + slot as f32 * STEP_X;
                let last = style.hit(rect, pos2(edge - 0.5, y), true).unwrap();
                assert_eq!((last.0, last.1), (slot * 24 + 23, row));
                assert_ne!(last.2, 0);
                assert_eq!(style.hit(rect, pos2(edge, y), false), None);
            }
        }
    }

    #[test]
    fn lcd_modules_have_transparent_gutters() {
        let frame = Display {
            lines: [[0x7fffff; 96]; 2],
            info: [0x7fffff; 48],
        };
        let lcd = lcd_image(&frame);
        assert!(lcd.width() > 5 * MODULE_W);
        assert!(lcd.height() > 2 * COL_H);
        for y in 0..lcd.height() {
            for x in 0..lcd.width() {
                if x % TILE_W >= MODULE_W || y % TILE_H >= COL_H {
                    assert_eq!(lcd[(x, y)], Color32::TRANSPARENT);
                }
            }
        }
    }
}
