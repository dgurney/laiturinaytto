//! Front elevation based on photographs of the Vuosaari sign and the last installed display.
use crate::machine::Display;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, TextureHandle, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

const CLOCK: usize = 454;
const SIGN: usize = 1494;
const JOIN: usize = 8;
const HEIGHT: usize = 444;
const STEP_X: f32 = 254.;
const STEP_Y: f32 = 108.;
const PANEL_X: usize = (SIGN - 5 * STEP_X as usize) / 2;
const PANEL_Y: usize = 127;
const PANEL_HEIGHT: usize = 94;
const MODULE_X: f32 = PANEL_X as f32 + 5.;
const MODULE_Y: f32 = PANEL_Y as f32 + 19.;
const PITCH: f32 = 10.2;
const OFFSETS: [Vec2; 4] = [Vec2::LEFT, Vec2::RIGHT, Vec2::UP, Vec2::DOWN];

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
    #[cfg(not(target_arch = "wasm32"))]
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
    decals: Option<TextureHandle>,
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
        let center = self.at(x + 227., 240.);
        let ink = Color32::from_rgb(40, 38, 40);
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
        let hands = |pivot: Pos2, color| {
            let side = hour.rot90() * 7.5;
            let base = pivot - hour * 28.;
            let shoulder = pivot + hour * 72.;
            self.painter.add(egui::Shape::convex_polygon(
                vec![
                    base - side,
                    shoulder - side,
                    pivot + hour * 80.,
                    shoulder + side,
                    base + side,
                ],
                color,
                Stroke::NONE,
            ));
            self.painter.line_segment(
                [pivot - minute * 34., pivot + minute * 121.],
                Stroke::new(11. * self.scale, color),
            );
        };
        for offset in OFFSETS {
            let shadow = center + (vec2(-8., 9.) + offset * 2.) * self.scale;
            hands(shadow, Color32::from_black_alpha(14));
        }
        hands(center, ink);
        self.painter
            .circle_filled(center, 6. * self.scale, Color32::from_rgb(49, 47, 48));
    }

    fn track_decal(&self, style: Appearance, decals: &TextureHandle) {
        // tools/decals.sh renders one complete decal per row at 3× scale.
        let size = vec2(352., 64.);
        let x = if style.layout == Layout::Right {
            42.
        } else {
            SIGN as f32 - 42. - size.x
        };
        let rect = Rect::from_min_size(self.at(style.sign_x() as f32 + x, 324.), size * self.scale);
        let uv = Rect::from_min_size(pos2(0., (style.track - 1) as f32 / 3.), vec2(1., 1. / 3.));
        // The lettering sits on the cover glass, above the recessed panel.
        for offset in OFFSETS {
            let shadow = rect.translate((vec2(-3., 7.) + offset * 2.5) * self.scale);
            self.painter
                .image(decals.id(), shadow, uv, Color32::from_black_alpha(20));
        }
        self.painter
            .image(decals.id(), rect, uv, Color32::from_rgb(251, 105, 50));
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
const TEXTURE_OPTIONS: egui::TextureOptions = egui::TextureOptions {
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
    let colors = [0, 64, 127, 191, 255].map(|a| Color32::from_rgba_unmultiplied(34, 33, 36, a));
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
                    .load_texture("cabinet", image, TEXTURE_OPTIONS),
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
                    .load_texture("lcd", lcd_image(display), TEXTURE_OPTIONS),
            )
        });
        if previous != display {
            texture.set(lcd_image(display), TEXTURE_OPTIONS);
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
            let decals = self.decals.get_or_insert_with(|| {
                let png = image::load_from_memory(include_bytes!("decals.png"))
                    .unwrap()
                    .into_rgba8();
                let size = [png.width() as usize, png.height() as usize];
                let image = egui::ColorImage::from_rgba_unmultiplied(size, &png);
                painter.ctx().load_texture("decals", image, TEXTURE_OPTIONS)
            });
            c.track_decal(style, decals);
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

// White maker's mark printed in the black border of the display glass.
const AEG: [&[u8; 48]; 15] = [
    b"....#######.....##############........#####.....",
    b"....#######.....##############......##########..",
    b".....#######......#####....###.....#####..####..",
    b".....#######......#####.....##....#####....###..",
    b"....########......#####...........####......##..",
    b"....###.#####.....#####...##.....#####..........",
    b"....##..#####.....##########.....#####....######",
    b"...###..#####.....##########.....#####....######",
    b"...##...######....#####...##.....#####.....####.",
    b"...###########....#####..........#####.....####.",
    b"..############....#####......##...####.....####.",
    b"..###.....#####...#####.....###...#####....####.",
    b"..##......#####...#####....####....#####..#####.",
    b"######...#######.##############.....###########.",
    b"######...#######.#############........######....",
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
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let grain = ((seed >> 24) as f32 - 127.) * 0.033;
        let [r, g, b] = panel(u, y, w).map(|v| (v + grain) as u8);
        *pixel = Color32::from_rgb(r, g, b);
    }
    for (y, row) in AEG.iter().enumerate() {
        for (x, &dot) in row.iter().enumerate() {
            if dot == b'#' {
                image[(style.sign_x() + 1395 + x, 422 + y)] = Color32::from_rgb(234, 231, 227);
            }
        }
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
    if d > 21. || dot * dot + cross * cross < (d - 4.) * 0.72 {
        let v = 14. + beam(d, 43., 2.) * 9.;
        return [v + 1., v, v + 5.];
    }

    let xf = x as f32;
    let yf = y as f32;
    let side = dx as f32;
    let light = 0.09 * (yf - 220.) + 4. * (xf * 0.006).sin();
    let mut v = 172. + light;
    let mut warm = 17.;
    if (85..373).contains(&y) {
        let (recess, rail_bottom) = if w == CLOCK { (88., 109.) } else { (92., 118.) };
        if yf < rail_bottom && yf - 85. < (side - 43.) * 0.75 {
            // Underside of the top rail and its shadow across the back plate.
            v = 81. - 16. * beam(yf, rail_bottom - 12., 11.) + 29. * beam(yf, rail_bottom, 9.);
            warm = 8.;
        } else if side < recess {
            v = 139. + light + 0.24 * (side - 45.) - 42. * beam(yf, 85., 47.);
            warm = 14.;
        } else if w == CLOCK {
            v = 164. + light - 18. * beam(side, recess, 63.) - 24. * beam(yf, rail_bottom, 28.);
            warm = 12.;
        } else {
            if (PANEL_Y..PANEL_Y + STEP_Y as usize + PANEL_HEIGHT).contains(&y) && dx >= PANEL_X {
                let local_x = (x - PANEL_X) as f32 % STEP_X;
                let local_y = (y - PANEL_Y) as f32 % STEP_Y;
                return lcd_panel(local_x, local_y, light);
            }
            v = 171. + light - 17. * beam(side, recess, 35.) - 23. * beam(yf, 343., 2.);
            warm = 10.;
            if (360..373).contains(&y) && (361..398).contains(&dx) {
                v += 12. * beam(yf, 362., 2.) - 54. * beam(yf, 370., 2.);
                v -= 34. * beam(side, 362., 2.);
            }
        }
        v -= 31. * beam(side, recess, 2.);
    }
    v -= 23. * beam(yf, 85., 2.) + 12. * beam(yf, 373., 2.);
    v -= 80. * (1. - ((edge as f32 - 31.) / 25.).clamp(0., 1.)).powi(2);
    [v + warm * 0.5, v, v - warm]
}

fn lcd_panel(x: f32, y: f32, light: f32) -> [f32; 3] {
    let joint = x.min(STEP_X - x);
    let height = PANEL_HEIGHT as f32;
    if y >= height {
        let v = 177. + light - 29. * beam(y, height, 3.) - 22. * beam(y, STEP_Y, 2.);
        return [v + 5., v, v - 11.];
    }
    if (4.0..248.0).contains(&x) && (18.0..80.0).contains(&y) {
        let v = 161. + light - 11. * beam(y, 18., 11.) - 6. * beam(x, 4., 19.);
        return [v + 7., v, v - 17.];
    }
    let mut v = 156. + light - 39. * beam(joint, 0., 3.) + 12. * beam(x, 4., 2.)
        - 49. * beam(y, 0., 3.)
        - 22. * beam(y, height, 2.);
    if joint > 4. {
        v -= 35. * beam(y, 17., 2.) - 9. * beam(y, 81., 2.);
    }
    [v + 5., v, v - 10.]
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
