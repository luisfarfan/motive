//! The backgrounds Motive ships. Every pixel is computed here from gradients,
//! sine waves and an integer hash: there is no photograph, no downloaded file
//! and no third-party artwork, so there is no licence to track. They are
//! written once, as PNG, into the private data directory and handed to libobs
//! like any other managed file.
use super::BundledBackground;
use anyhow::Context;
use image::{Rgb, RgbImage};
use std::path::PathBuf;

pub const WIDTH: u32 = 1280;
pub const HEIGHT: u32 = 720;

type Colour = [f32; 3];

fn rgb(hex: u32) -> Colour {
    [
        ((hex >> 16) & 0xff) as f32 / 255.,
        ((hex >> 8) & 0xff) as f32 / 255.,
        (hex & 0xff) as f32 / 255.,
    ]
}
fn mix(a: Colour, b: Colour, t: f32) -> Colour {
    let t = t.clamp(0., 1.);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}
fn add(a: Colour, b: Colour, amount: f32) -> Colour {
    [
        a[0] + b[0] * amount,
        a[1] + b[1] * amount,
        a[2] + b[2] * amount,
    ]
}
fn smooth(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}
/// Piecewise gradient over `stops` of (position, colour).
fn ramp(stops: &[(f32, u32)], t: f32) -> Colour {
    for pair in stops.windows(2) {
        if t <= pair[1].0 {
            let span = (pair[1].0 - pair[0].0).max(1e-6);
            return mix(rgb(pair[0].1), rgb(pair[1].1), (t - pair[0].0) / span);
        }
    }
    rgb(stops[stops.len() - 1].1)
}
/// Deterministic value in 0..1 for an integer lattice point.
fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9e37_79b1)
        ^ (y as u32).wrapping_mul(0x85eb_ca6b)
        ^ seed.wrapping_mul(0xc2b2_ae35);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    (h & 0xff_ffff) as f32 / 16_777_215.
}
/// Smooth value noise, about one feature per unit.
fn noise(x: f32, y: f32, seed: u32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (ux, uy) = (fx * fx * (3. - 2. * fx), fy * fy * (3. - 2. * fy));
    let (ix, iy) = (x0 as i32, y0 as i32);
    let top = hash(ix, iy, seed) + (hash(ix + 1, iy, seed) - hash(ix, iy, seed)) * ux;
    let bottom = hash(ix, iy + 1, seed) + (hash(ix + 1, iy + 1, seed) - hash(ix, iy + 1, seed)) * ux;
    top + (bottom - top) * uy
}
/// Soft round glow: 1 at the centre, 0 at `radius`.
fn glow(u: f32, v: f32, cx: f32, cy: f32, radius: f32) -> f32 {
    let aspect = WIDTH as f32 / HEIGHT as f32;
    let distance = (((u - cx) * aspect).powi(2) + (v - cy).powi(2)).sqrt();
    (1. - distance / radius).clamp(0., 1.)
}

/// `u` and `v` run 0..1 from the top left corner.
fn beach(u: f32, v: f32) -> Colour {
    let horizon = 0.52;
    // Shoreline: the sea meets the sand along a slow double wave.
    let shore = 0.70 + 0.035 * (u * 5.2 + 0.6).sin() + 0.012 * (u * 13.0).sin() + (u - 0.5) * 0.10;
    if v < horizon {
        let mut sky = ramp(
            &[(0., 0x2f8fd8), (0.55, 0x74c0ee), (1., 0xd8f1fb)],
            v / horizon,
        );
        // Two layers of thin cloud, denser towards the horizon.
        let cloud = noise(u * 5.0, v * 16.0, 11) * 0.6 + noise(u * 11.0 + 3.0, v * 34.0, 12) * 0.4;
        sky = mix(sky, rgb(0xffffff), smooth(0.56, 0.82, cloud) * 0.75 * smooth(0.02, 0.4, v));
        let sun = glow(u, v, 0.78, 0.17, 0.30);
        sky = add(sky, rgb(0xfff2b0), sun.powi(3) * 0.55);
        mix(sky, rgb(0xfffbe6), smooth(0.80, 0.86, glow(u, v, 0.78, 0.17, 0.30)))
    } else if v < shore {
        let depth = (v - horizon) / (shore - horizon);
        let mut sea = ramp(
            &[(0., 0x0f6fa8), (0.45, 0x1798b8), (0.85, 0x4fd0c8), (1., 0xa8ecdf)],
            depth,
        );
        // Wave crests: thin bright lines that get closer together far away.
        let wave = ((depth * depth * 46.0 + (u * 9.0).sin() * 0.9 + noise(u * 14.0, depth * 9.0, 21) * 2.2)
            * std::f32::consts::TAU
            / 6.0)
            .sin();
        sea = mix(sea, rgb(0xe9fbff), smooth(0.86, 1.0, wave) * 0.35 * (0.3 + depth));
        // Sun path on the water.
        let path = (1. - ((u - 0.78).abs() / 0.10)).clamp(0., 1.) * (1. - depth) * noise(u * 60.0, v * 220.0, 22);
        sea = add(sea, rgb(0xfff4c4), path * 0.45);
        // Foam where the water runs out.
        mix(sea, rgb(0xffffff), smooth(0.90, 1.0, depth) * 0.85)
    } else {
        let depth = (v - shore) / (1. - shore);
        let mut sand = ramp(&[(0., 0xc9a877), (0.12, 0xe6cb98), (1., 0xf3dfb4)], depth);
        // Wet sand is darker next to the water; grain everywhere.
        sand = mix(sand, rgb(0xa98c62), (1. - smooth(0.0, 0.16, depth)) * 0.5);
        let grain = noise(u * 420.0, v * 240.0, 31) - 0.5;
        let ripple = (noise(u * 9.0, v * 30.0, 32) - 0.5) * 0.06;
        add(sand, [1., 0.95, 0.8], grain * 0.05 + ripple)
    }
}
fn sunset(u: f32, v: f32) -> Colour {
    let horizon = 0.62;
    let sun = (0.5, horizon - 0.02);
    let mut colour = if v < horizon {
        let sky = ramp(
            &[(0., 0x241a52), (0.35, 0x6b2f7a), (0.65, 0xd9566a), (0.88, 0xf79a4d), (1., 0xffd27a)],
            v / horizon,
        );
        let halo = glow(u, v, sun.0, sun.1, 0.55);
        let mut sky = add(sky, rgb(0xffb45a), halo.powi(2) * 0.45);
        // Long flat clouds lit from below.
        let cloud = noise(u * 3.2, v * 22.0, 41) * 0.65 + noise(u * 8.0, v * 50.0, 42) * 0.35;
        let band = smooth(0.58, 0.78, cloud) * smooth(0.10, 0.45, v) * (1. - smooth(0.52, 0.60, v));
        sky = mix(sky, rgb(0x4a2a5e), band * 0.55);
        sky = add(sky, rgb(0xff8a5c), band * smooth(0.60, 0.80, cloud) * 0.25);
        mix(sky, rgb(0xfff3c2), smooth(0.86, 0.90, glow(u, v, sun.0, sun.1, 0.50)))
    } else {
        // Calm water: the sky mirrored, darker, with a broken sun path.
        let mirrored = horizon - (v - horizon) * (horizon / (1. - horizon));
        let sky = ramp(
            &[(0., 0x241a52), (0.35, 0x6b2f7a), (0.65, 0xd9566a), (0.88, 0xf79a4d), (1., 0xffd27a)],
            (mirrored / horizon).clamp(0., 1.),
        );
        let depth = (v - horizon) / (1. - horizon);
        let mut water = mix(sky, rgb(0x1a1436), 0.35 + depth * 0.4);
        let streak = noise(u * 26.0, v * 190.0, 43);
        let path = (1. - (u - sun.0).abs() / (0.05 + depth * 0.16)).clamp(0., 1.);
        water = add(water, rgb(0xffc978), path * smooth(0.35, 0.8, streak) * (0.75 - depth * 0.4));
        water
    };
    // Two ranges of hills in front of the sun, the nearer one darker.
    for (base, height, frequency, seed, tint) in [
        (horizon, 0.085, 2.3, 44u32, 0x3b2154u32),
        (horizon + 0.004, 0.050, 4.1, 45, 0x1f1433),
    ] {
        let ridge = base
            - height * (0.55 + 0.45 * (u * frequency * std::f32::consts::PI + seed as f32).sin())
                * (0.6 + 0.4 * noise(u * frequency * 3.0, 0., seed));
        if v < base + 0.004 {
            colour = mix(colour, rgb(tint), smooth(ridge - 0.003, ridge + 0.003, v));
        }
    }
    colour
}
fn studio(u: f32, v: f32) -> Colour {
    let floor = 0.78;
    // A curved backdrop lit by one soft key light from the upper left.
    let wall = ramp(&[(0., 0x20262f), (0.6, 0x2b3440), (1., 0x343f4d)], v / floor);
    let key = glow(u, v, 0.34, 0.30, 0.95);
    let fill = glow(u, v, 0.86, 0.46, 0.60);
    let mut colour = add(wall, rgb(0x6f8aa6), key.powi(2) * 0.55);
    colour = add(colour, rgb(0xa8744e), fill.powi(2) * 0.20);
    if v >= floor {
        let depth = (v - floor) / (1. - floor);
        let ground = ramp(&[(0., 0x39424e), (1., 0x14181e)], depth);
        // The floor picks up the light above it, fading towards the camera.
        colour = add(ground, rgb(0x6f8aa6), key.powi(2) * 0.30 * (1. - depth));
    } else {
        // The seam between wall and floor is a soft shadow, not a line.
        colour = mix(colour, rgb(0x14181e), smooth(floor - 0.05, floor, v) * 0.35);
    }
    // Vignette.
    let edge = ((u - 0.5).powi(2) * 1.6 + (v - 0.5).powi(2) * 1.2).sqrt();
    mix(colour, rgb(0x0b0d11), smooth(0.45, 1.0, edge) * 0.7)
}
fn night(u: f32, v: f32) -> Colour {
    let (x, y) = ((u * WIDTH as f32) as i32, (v * HEIGHT as f32) as i32);
    let mut colour = ramp(
        &[(0., 0x050a1c), (0.55, 0x0f1f47), (0.82, 0x2a2f66), (1., 0x4a3a6e)],
        v,
    );
    // Stars: one candidate per 6 px cell, a few of them bright.
    let (cx, cy) = (x.div_euclid(6), y.div_euclid(6));
    let chance = hash(cx, cy, 51);
    if chance > 0.93 && v < 0.7 {
        let (sx, sy) = (
            cx * 6 + (hash(cx, cy, 52) * 6.) as i32,
            cy * 6 + (hash(cx, cy, 53) * 6.) as i32,
        );
        let distance = (((x - sx).pow(2) + (y - sy).pow(2)) as f32).sqrt();
        let size = 0.8 + (chance - 0.93) * 22.;
        colour = add(
            colour,
            rgb(0xdfe8ff),
            (1. - distance / size).clamp(0., 1.) * (0.4 + hash(cx, cy, 54) * 0.6) * (1. - v),
        );
    }
    let moon = glow(u, v, 0.80, 0.20, 0.075);
    colour = add(colour, rgb(0x9db4e8), glow(u, v, 0.80, 0.20, 0.42).powi(3) * 0.35);
    if moon > 0. {
        let craters = noise(u * 70.0, v * 40.0, 55) * 0.12;
        colour = mix(colour, add(rgb(0xf1f4ff), [-1., -1., -1.], craters), smooth(0.0, 0.10, moon));
    }
    // Skyline: two rows of buildings, the nearer one lower and darker.
    for (cell, min_top, max_top, seed, wall, lit) in [
        (46, 0.50, 0.74, 61u32, 0x121a36u32, 0.22f32),
        (64, 0.62, 0.84, 62, 0x070b18, 0.34),
    ] {
        let column = x.div_euclid(cell);
        let top = min_top + (max_top - min_top) * hash(column, 0, seed);
        let gap = x.rem_euclid(cell) >= cell - 3;
        if v > top && !gap {
            colour = rgb(wall);
            // Windows on an 8 x 10 px grid, lit at random.
            let (wx, wy) = (x.rem_euclid(cell).div_euclid(8), y.div_euclid(10));
            let inside = (2..6).contains(&x.rem_euclid(cell).rem_euclid(8)) && (2..7).contains(&y.rem_euclid(10));
            if inside && hash(column * 31 + wx, wy, seed + 7) < lit && v > top + 0.012 {
                let warm = hash(column * 31 + wx, wy, seed + 9);
                colour = mix(rgb(0xffd98a), rgb(0x9fd0ff), smooth(0.7, 0.9, warm));
            }
        }
    }
    colour
}

/// The finished 1280 × 720 picture of one background.
pub fn render(name: BundledBackground) -> RgbImage {
    let scene: fn(f32, f32) -> Colour = match name {
        BundledBackground::Beach => beach,
        BundledBackground::Sunset => sunset,
        BundledBackground::Studio => studio,
        BundledBackground::Night => night,
    };
    RgbImage::from_fn(WIDTH, HEIGHT, |x, y| {
        let colour = scene(
            (x as f32 + 0.5) / WIDTH as f32,
            (y as f32 + 0.5) / HEIGHT as f32,
        );
        // Half a step of ordered noise hides the banding of long gradients.
        let dither = (hash(x as i32, y as i32, 7) - 0.5) / 255.;
        Rgb(colour.map(|c| ((c + dither).clamp(0., 1.) * 255. + 0.5) as u8))
    })
}
pub fn directory() -> PathBuf {
    crate::paths::data_dir().join("backgrounds")
}
/// Path of the PNG of a background, written first if it does not exist yet.
/// The name carries the picture's version, so a changed scene gets a new file.
pub fn ensure(name: BundledBackground) -> anyhow::Result<PathBuf> {
    let directory = directory();
    let path = directory.join(name.file_name());
    if path
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() > 1024)
    {
        return Ok(path);
    }
    std::fs::create_dir_all(&directory).context("BUNDLED_BACKGROUND_UNAVAILABLE")?;
    // Write beside the target and rename: a reader never sees half a file.
    let partial = directory.join(format!(".{}.{}.tmp", name.file_name(), std::process::id()));
    let written = render(name)
        .save_with_format(&partial, image::ImageFormat::Png)
        .context("BUNDLED_BACKGROUND_UNAVAILABLE")
        .and_then(|()| std::fs::rename(&partial, &path).context("BUNDLED_BACKGROUND_UNAVAILABLE"));
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mean(image: &RgbImage, x: std::ops::Range<u32>, y: std::ops::Range<u32>) -> [f32; 3] {
        let mut sum = [0f32; 3];
        let count = (x.len() * y.len()) as f32;
        for py in y {
            for px in x.clone() {
                for (total, channel) in sum.iter_mut().zip(image.get_pixel(px, py).0) {
                    *total += channel as f32;
                }
            }
        }
        sum.map(|v| v / count)
    }

    #[test]
    fn every_background_is_a_full_size_picture_with_real_content() {
        for name in BundledBackground::ALL {
            let image = render(name);
            assert_eq!(image.dimensions(), (WIDTH, HEIGHT));
            // Deterministic: the same build always draws the same pixels.
            assert_eq!(image.as_raw(), render(name).as_raw(), "{name:?}");
            let mut colours = std::collections::BTreeSet::new();
            for pixel in image.pixels().step_by(97) {
                colours.insert(pixel.0);
            }
            assert!(colours.len() > 500, "{name:?} has {} colours", colours.len());
        }
    }

    #[test]
    fn the_beach_has_sky_above_sea_above_sand() {
        let image = render(BundledBackground::Beach);
        let sky = mean(&image, 100..400, 40..120);
        let sea = mean(&image, 100..400, 400..440);
        let sand = mean(&image, 500..800, 680..715);
        assert!(sky[2] > sky[0] + 40., "blue sky {sky:?}");
        assert!(sea[2] > sea[0] + 60. && sea[1] > sea[0], "teal sea {sea:?}");
        assert!(sand[0] > sand[2] + 40. && sand[0] > 180., "warm sand {sand:?}");
    }

    #[test]
    fn scenes_differ_in_mood() {
        let brightness = |name| {
            let m = mean(&render(name), 0..WIDTH, 0..HEIGHT);
            (m[0] + m[1] + m[2]) / 3.
        };
        assert!(brightness(BundledBackground::Beach) > 140.);
        assert!(brightness(BundledBackground::Night) < 60.);
        assert!(brightness(BundledBackground::Studio) < 90.);
        let sunset = mean(&render(BundledBackground::Sunset), 0..WIDTH, 300..440);
        assert!(sunset[0] > sunset[2], "warm horizon {sunset:?}");
    }
}
