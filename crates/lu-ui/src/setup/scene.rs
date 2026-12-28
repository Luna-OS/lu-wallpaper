//! The icon of the program as a living picture: a moon that rises over the hills and becomes full
//! while the work goes on.

use eframe::egui::{
    Color32, ColorImage, Context, Mesh, Painter, Pos2, Rect, Shape, TextureHandle, TextureOptions,
    Vec2, lerp, pos2, remap_clamp, vec2,
};
use std::f32::consts::{PI, TAU};

const MOON_RADIUS: f32 = 84.0;
/// Pixels of the picture of the moon, enough for a scale of 200 %.
const MOON_PIXELS: usize = 344;
const STARS: usize = 150;
const FIREFLIES: usize = 14;

pub struct Scene {
    surface: Vec<Point>,
    moon: Option<TextureHandle>,
    /// How full the moon in the texture is.
    lit: f32,
    /// Follows the mouse with a delay.
    look: Vec2,
}

/// Point on the surface of the moon.
struct Point {
    normal: [f32; 3],
    brightness: f32,
    /// Less than 1 at the edge.
    coverage: f32,
}

impl Scene {
    pub fn new() -> Self {
        Self {
            surface: surface(),
            moon: None,
            lit: -1.0,
            look: Vec2::ZERO,
        }
    }

    /// `night` goes from 0 (evening, small crescent) to 1 (full moon), `wishes` sends more
    /// shooting stars.
    pub fn paint(&mut self, painter: &Painter, area: Rect, time: f32, night: f32, wishes: bool) {
        let context = painter.ctx();
        let target = context.pointer_latest_pos().map_or(Vec2::ZERO, |p| {
            ((p - area.center()) / area.size()).clamp(Vec2::splat(-0.5), Vec2::splat(0.5))
        });
        let delay = context.input(|i| i.stable_dt).min(0.1);
        self.look += (target - self.look) * (delay * 4.0).min(1.0);

        sky(painter, area, night);
        let moon = area.min + area.size() * vec2(0.755, lerp(0.50..=0.36, smooth(night)))
            - self.look * 10.0;
        stars(painter, area, time, night, moon, self.look);
        shooting_star(painter, area, time, wishes);
        self.moon(painter, moon, night);
        for layer in 0..3 {
            hill(painter, area, layer, night, self.look);
        }
        fireflies(painter, area, time, night, self.look);
    }

    fn moon(&mut self, painter: &Painter, center: Pos2, night: f32) {
        let light = lerp(0.25..=1.0, night);
        glow(
            painter,
            center,
            MOON_RADIUS * 4.2,
            [150, 110, 255],
            0.30 * light,
        );
        glow(
            painter,
            center,
            MOON_RADIUS * 2.0,
            [255, 226, 190],
            0.34 * light,
        );
        if self.moon.is_none() || (self.lit - night).abs() > 0.004 {
            self.lit = night;
            let image = self.photograph(night);
            match &mut self.moon {
                Some(texture) => texture.set(image, TextureOptions::LINEAR),
                None => self.moon = Some(load(painter.ctx(), image)),
            }
        }
        if let Some(texture) = &self.moon {
            painter.image(
                texture.id(),
                Rect::from_center_size(center, Vec2::splat(MOON_RADIUS * 2.0)),
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
    }

    /// Moves the sun around the moon, from almost behind it to the front.
    fn photograph(&self, night: f32) -> ColorImage {
        let angle = lerp(0.70..=0.0, night) * PI;
        let tilt = lerp(0.55..=0.0, night);
        let sun = [
            -angle.sin() * tilt.cos(),
            angle.sin() * tilt.sin(),
            angle.cos(),
        ];
        let pixels = self.surface.iter().map(|point| {
            let facing: f32 = point.normal.iter().zip(sun).map(|(n, s)| n * s).sum();
            let light = remap_clamp(facing, -0.02..=0.34, 0.0..=1.0).powf(0.7);
            let bright = light * point.brightness * point.coverage;
            // The dark side hides what is behind it, but the earth shines on it a little.
            let dark = 0.42 * (1.0 - light) * point.coverage;
            let channel = |full: f32, earth: f32| (full * bright + earth * dark) as u8;
            Color32::from_rgba_premultiplied(
                channel(255.0, 74.0),
                channel(243.0, 46.0),
                channel(214.0, 142.0),
                (255.0 * (light * point.coverage + dark)) as u8,
            )
        });
        ColorImage::new([MOON_PIXELS; 2], pixels.collect())
    }
}

fn load(context: &Context, image: ColorImage) -> TextureHandle {
    context.load_texture("moon", image, TextureOptions::LINEAR)
}

fn surface() -> Vec<Point> {
    let radius = MOON_PIXELS as f32 / 2.0;
    let craters: Vec<_> = (0..26)
        .map(|i| {
            let (angle, distance) = (random(i, 1) * TAU, random(i, 2).sqrt() * 0.86);
            let size = 0.035 + 0.10 * random(i, 3).powi(3);
            (angle.cos() * distance, angle.sin() * distance, size)
        })
        .collect();
    let point = |i: usize| {
        let x = ((i % MOON_PIXELS) as f32 + 0.5) / radius - 1.0;
        let y = ((i / MOON_PIXELS) as f32 + 0.5) / radius - 1.0;
        let distance = x.hypot(y);
        // Dark plains with frayed edges.
        let fray = |x: f32, y: f32| {
            0.55 * noise(x, y) + 0.28 * noise(x * 2.3, y * 2.3) + 0.17 * noise(x * 5.1, y * 5.1)
        };
        let (dx, dy) = (fray(x * 2.0 + 9.0, y * 2.0), fray(x * 2.0, y * 2.0 + 7.0));
        let plains = fray(x * 1.5 + dx + 4.4, y * 1.5 + dy + 1.2);
        let mut brightness = 1.06 - 0.20 * smooth(remap_clamp(plains, 0.42..=0.62, 0.0..=1.0));
        brightness -= 0.05 * noise(x * 14.0, y * 14.0);
        // A little darker towards the edge, otherwise it looks like a coin.
        brightness *= 1.0 - 0.16 * distance.powi(4);
        for (cx, cy, size) in &craters {
            let d = (x - cx).hypot(y - cy) / size;
            if d < 1.25 {
                // Dark inside, bright rim.
                brightness += 0.09 * (-((d - 1.0) / 0.16).powi(2)).exp();
                brightness -= 0.08 * smooth(remap_clamp(d, 0.95..=0.6, 0.0..=1.0));
            }
        }
        Point {
            normal: [x, y, (1.0 - distance * distance).max(0.0).sqrt()],
            brightness: brightness.min(1.0),
            coverage: ((1.0 - distance) * radius).clamp(0.0, 1.0),
        }
    };
    (0..MOON_PIXELS * MOON_PIXELS).map(point).collect()
}

fn sky(painter: &Painter, area: Rect, night: f32) {
    // Height, colour in the evening, colour at night.
    const COLORS: [(f32, [u8; 3], [u8; 3]); 4] = [
        (0.0, [38, 26, 104], [9, 7, 30]),
        (0.42, [96, 58, 190], [30, 21, 84]),
        (0.70, [196, 104, 178], [70, 44, 142]),
        (1.0, [250, 168, 160], [124, 80, 176]),
    ];
    let mut mesh = Mesh::default();
    for (i, (y, evening, dark)) in COLORS.into_iter().enumerate() {
        let color = mix(evening, dark, smooth(night));
        let y = lerp(area.y_range(), y * 0.92);
        mesh.colored_vertex(pos2(area.left(), y), color);
        mesh.colored_vertex(pos2(area.right(), y), color);
        if i > 0 {
            strip(&mut mesh);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// Connects the last two pairs of vertices.
fn strip(mesh: &mut Mesh) {
    let n = mesh.vertices.len() as u32;
    mesh.add_triangle(n - 4, n - 3, n - 2);
    mesh.add_triangle(n - 3, n - 2, n - 1);
}

fn stars(painter: &Painter, area: Rect, time: f32, night: f32, moon: Pos2, look: Vec2) {
    for i in 0..STARS {
        let depth = random(i, 12);
        let place = vec2(random(i, 10), random(i, 11).powf(1.3) * 0.74);
        let position = area.min + area.size() * place - look * (2.0 + 6.0 * depth);
        if position.distance(moon) < MOON_RADIUS + 1.0 {
            continue;
        }
        let twinkle = 0.72 + 0.28 * (time * lerp(0.7..=2.6, random(i, 13)) + i as f32).sin();
        // Fade out towards the bright horizon.
        let height = 1.0 - place.y * lerp(1.25..=0.75, night);
        let alpha = lerp(0.35..=1.0, night) * twinkle * height * lerp(0.35..=1.0, depth);
        let color = Color32::from_rgb(236, 230, 255).gamma_multiply(alpha.clamp(0.0, 1.0));
        painter.circle_filled(position, lerp(0.5..=1.45, depth * depth), color);
    }
}

fn shooting_star(painter: &Painter, area: Rect, time: f32, wishes: bool) {
    let every = if wishes { 1.7 } else { 7.0 };
    let (number, age) = ((time / every) as usize, time % every);
    const LIFE: f32 = 0.9;
    if age > LIFE || (number == 0 && !wishes) {
        return;
    }
    let t = age / LIFE;
    // Not across the text on the left.
    let start = area.min
        + area.size()
            * vec2(
                lerp(0.46..=0.72, random(number, 20)),
                random(number, 21) * 0.14,
            );
    let direction = Vec2::angled(lerp(0.28..=0.55, random(number, 22)));
    let head = start + direction * 340.0 * t;
    let tail = head - direction * 110.0 * (t * 4.0).min(1.0);
    let side = direction.rot90() * 1.3;
    let light = (1.0 - t).powf(0.6);
    let mut mesh = Mesh::default();
    let color = Color32::from_rgb(255, 246, 230).gamma_multiply(light);
    mesh.colored_vertex(tail, Color32::TRANSPARENT);
    mesh.colored_vertex(head + side, color);
    mesh.colored_vertex(head - side, color);
    mesh.add_triangle(0, 1, 2);
    painter.add(Shape::mesh(mesh));
    glow(painter, head, 9.0, [255, 240, 220], 0.8 * light);
}

fn hill(painter: &Painter, area: Rect, layer: usize, night: f32, look: Vec2) {
    // Colour at the top and further down, each in the evening and at night.
    const COLORS: [[[u8; 3]; 4]; 3] = [
        [[132, 74, 178], [50, 33, 112], [92, 52, 158], [36, 24, 88]],
        [[84, 48, 146], [32, 22, 80], [58, 34, 118], [22, 15, 60]],
        [[40, 24, 86], [15, 11, 44], [26, 16, 62], [9, 7, 28]],
    ];
    const STEPS: usize = 96;
    let [top, top_night, low, low_night] = COLORS[layer];
    let depth = layer as f32;
    let shift = look.x * (10.0 + 14.0 * depth);
    let base = lerp(area.y_range(), 0.735 + 0.085 * depth) - look.y * (3.0 + 4.0 * depth);
    let (top, low) = (
        mix(top, top_night, smooth(night)),
        mix(low, low_night, smooth(night)),
    );
    let mut mesh = Mesh::default();
    for i in 0..=STEPS {
        let x = lerp(area.x_range(), i as f32 / STEPS as f32);
        let u = (x + shift - area.left()) / area.width() * TAU + depth * 2.1;
        let y = base
            + 17.0 * (u * 0.9 + depth).sin()
            + 8.0 * (u * 2.1 + 1.3 * depth).sin()
            + 2.5 * (u * 5.3 + 0.7).sin();
        // The first row is transparent, that makes a smooth edge.
        mesh.colored_vertex(pos2(x, y - 1.0), Color32::TRANSPARENT);
        mesh.colored_vertex(pos2(x, y), top);
        mesh.colored_vertex(pos2(x, y + 70.0), low);
        mesh.colored_vertex(pos2(x, area.bottom().max(y + 71.0)), low);
        if i > 0 {
            let n = mesh.vertices.len() as u32;
            for row in 0..3 {
                let (left, right) = (n - 8 + row, n - 4 + row);
                mesh.add_triangle(left, left + 1, right);
                mesh.add_triangle(left + 1, right, right + 1);
            }
        }
    }
    painter.add(Shape::mesh(mesh));
}

fn fireflies(painter: &Painter, area: Rect, time: f32, night: f32, look: Vec2) {
    for i in 0..FIREFLIES {
        let (speed, phase) = (lerp(0.10..=0.24, random(i, 30)), random(i, 31) * TAU);
        let place = vec2(random(i, 32), lerp(0.80..=0.97, random(i, 33)));
        let wander = vec2(
            (time * speed + phase).sin() * 46.0,
            (time * speed * 1.7 + phase).cos() * 14.0,
        );
        let position = area.min + area.size() * place + wander - look * 40.0;
        let blink = (time * lerp(0.5..=1.1, random(i, 34)) + phase)
            .sin()
            .max(0.0);
        let light = blink * lerp(0.35..=1.0, night);
        glow(painter, position, 11.0, [255, 214, 120], 0.55 * light);
        painter.circle_filled(
            position,
            1.2,
            Color32::from_rgb(255, 240, 190).gamma_multiply(light),
        );
    }
}

/// Adds light around a point.
fn glow(painter: &Painter, center: Pos2, radius: f32, color: [u8; 3], strength: f32) {
    const RINGS: usize = 14;
    const SEGMENTS: u32 = 48;
    // Without opacity a colour is added to what is behind it.
    let light = |distance: f32| {
        let strength = strength * (1.0 - distance).powf(2.6);
        let [r, g, b] = color.map(|c| (f32::from(c) * strength) as u8);
        Color32::from_rgba_premultiplied(r, g, b, 0)
    };
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, light(0.0));
    for ring in 1..=RINGS {
        let distance = ring as f32 / RINGS as f32;
        for segment in 0..SEGMENTS {
            let angle = segment as f32 / SEGMENTS as f32 * TAU;
            mesh.colored_vertex(
                center + Vec2::angled(angle) * radius * distance,
                light(distance),
            );
        }
        let (outer, inner) = (
            1 + (ring as u32 - 1) * SEGMENTS,
            1 + (ring as u32).saturating_sub(2) * SEGMENTS,
        );
        for segment in 0..SEGMENTS {
            let next = (segment + 1) % SEGMENTS;
            if ring == 1 {
                mesh.add_triangle(0, outer + segment, outer + next);
            } else {
                mesh.add_triangle(inner + segment, outer + segment, outer + next);
                mesh.add_triangle(inner + segment, outer + next, inner + next);
            }
        }
    }
    painter.add(Shape::mesh(mesh));
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> Color32 {
    let channel = |i: usize| lerp(f32::from(a[i])..=f32::from(b[i]), t).round() as u8;
    Color32::from_rgb(channel(0), channel(1), channel(2))
}

/// Slow at both ends.
pub fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Always the same "random" number between 0 and 1 for the same thing.
fn random(index: usize, what: u32) -> f32 {
    let mut n = (index as u32).wrapping_mul(0x9e37_79b9) ^ what.wrapping_mul(0x85eb_ca6b);
    n = (n ^ (n >> 15)).wrapping_mul(0x2c1b_3c6d);
    n = (n ^ (n >> 12)).wrapping_mul(0x297a_2d39);
    (n ^ (n >> 15)) as f32 / u32::MAX as f32
}

/// Soft noise between 0 and 1.
fn noise(x: f32, y: f32) -> f32 {
    let corner = |dx: f32, dy: f32| {
        let (x, y) = ((x.floor() + dx) as i32, (y.floor() + dy) as i32);
        random((x + 64) as usize * 256 + (y + 64) as usize, 40)
    };
    let (tx, ty) = (smooth(x - x.floor()), smooth(y - y.floor()));
    lerp(
        lerp(corner(0.0, 0.0)..=corner(1.0, 0.0), tx)
            ..=lerp(corner(0.0, 1.0)..=corner(1.0, 1.0), tx),
        ty,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Share of the moon that is lit.
    fn lit(scene: &Scene, night: f32) -> f32 {
        let image = scene.photograph(night);
        let disc = PI / 4.0 * image.pixels().len() as f32;
        image.pixels().iter().filter(|p| p.r() > 100).count() as f32 / disc
    }

    #[test]
    fn moon_grows_with_the_progress() {
        let scene = Scene::new();
        let steps: Vec<f32> = (0..=10).map(|i| lit(&scene, i as f32 / 10.0)).collect();
        assert!(steps[0] > 0.05 && steps[0] < 0.30, "{steps:?}");
        assert!(steps[10] > 0.95, "{steps:?}");
        assert!(steps.windows(2).all(|w| w[0] < w[1]), "{steps:?}");
    }

    #[test]
    fn random_numbers_spread_out() {
        let numbers: Vec<f32> = (0..1000).map(|i| random(i, 7)).collect();
        assert!(numbers.iter().all(|n| (0.0..=1.0).contains(n)));
        let mean = numbers.iter().sum::<f32>() / 1000.0;
        assert!((0.45..0.55).contains(&mean), "{mean}");
    }
}
