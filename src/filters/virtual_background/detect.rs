//! Key colour detection for the green screen preset («Detectar color»).
//!
//! A backdrop is the saturated colour that dominates the frame and, above
//! all, its borders: the subject stands in the middle. The answer is the
//! average colour of the winning hue, so a dim or uneven real cloth gives the
//! colour it really has instead of an ideal green.
use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct Detection {
    /// 0xRRGGBB.
    pub color: u32,
    /// Share of the frame that has the detected hue.
    pub coverage: f32,
    /// Share of the outer tenth of the frame that has it.
    pub border_coverage: f32,
}

const BINS: usize = 36;
const MIN_SATURATION: f32 = 0.35;
const MIN_VALUE: f32 = 0.2;
const MIN_COVERAGE: f32 = 0.2;
const MIN_BORDER_COVERAGE: f32 = 0.4;

/// Hue in degrees, saturation and value of one pixel.
fn hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255., g as f32 / 255., b as f32 / 255.);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let hue = if delta == 0. {
        0.
    } else if max == r {
        60. * ((g - b) / delta).rem_euclid(6.)
    } else if max == g {
        60. * ((b - r) / delta + 2.)
    } else {
        60. * ((r - g) / delta + 4.)
    };
    (hue, if max == 0. { 0. } else { delta / max }, max)
}
/// `bgra` holds `width * height` premultiplied BGRA pixels, top row first.
pub fn dominant_key(bgra: &[u8], width: u32, height: u32) -> Option<Detection> {
    let (width, height) = (width as usize, height as usize);
    if width < 8 || height < 8 || bgra.len() != width * height * 4 {
        return None;
    }
    let (margin_x, margin_y) = ((width / 10).max(1), (height / 10).max(1));
    let border = |x: usize, y: usize| {
        x < margin_x || y < margin_y || x >= width - margin_x || y >= height - margin_y
    };
    // Pass 1: weighted hue histogram of the saturated, opaque pixels.
    let mut histogram = [0f32; BINS];
    let mut hues = vec![None; width * height];
    for y in 0..height {
        for x in 0..width {
            let p = &bgra[(y * width + x) * 4..][..4];
            if p[3] < 128 {
                continue;
            }
            let (hue, saturation, value) = hsv(p[2], p[1], p[0]);
            if saturation < MIN_SATURATION || value < MIN_VALUE {
                continue;
            }
            hues[y * width + x] = Some(hue);
            let bin = ((hue / 360. * BINS as f32) as usize).min(BINS - 1);
            histogram[bin] += if border(x, y) { 3. } else { 1. };
        }
    }
    // The winning hue is the centre of the heaviest three neighbouring bins.
    let window = |bin: usize| histogram[(bin + BINS - 1) % BINS] + histogram[bin] + histogram[(bin + 1) % BINS];
    let best = (0..BINS).max_by(|a, b| window(*a).total_cmp(&window(*b)))?;
    if window(best) == 0. {
        return None;
    }
    let centre = (best as f32 + 0.5) * 360. / BINS as f32;
    let near = |hue: f32| {
        let distance = (hue - centre).abs();
        distance.min(360. - distance) <= 15.
    };
    // Pass 2: average colour and coverage of that hue.
    let (mut sum, mut count, mut border_count, mut border_total) = ([0u64; 3], 0u64, 0u64, 0u64);
    for y in 0..height {
        for x in 0..width {
            let edge = border(x, y);
            border_total += u64::from(edge);
            if hues[y * width + x].is_some_and(near) {
                let p = &bgra[(y * width + x) * 4..][..4];
                for (total, channel) in sum.iter_mut().zip([p[2], p[1], p[0]]) {
                    *total += u64::from(channel);
                }
                count += 1;
                border_count += u64::from(edge);
            }
        }
    }
    let coverage = count as f32 / (width * height) as f32;
    let border_coverage = border_count as f32 / border_total.max(1) as f32;
    if coverage < MIN_COVERAGE || border_coverage < MIN_BORDER_COVERAGE {
        return None;
    }
    let channel = |total: u64| ((total + count / 2) / count) as u32;
    Some(Detection {
        color: channel(sum[0]) << 16 | channel(sum[1]) << 8 | channel(sum[2]),
        coverage,
        border_coverage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame of `backdrop` with a centred subject rectangle of `subject`.
    fn frame(backdrop: [u8; 3], subject: [u8; 3], share: f32) -> Vec<u8> {
        let (w, h) = (160usize, 90usize);
        let (sw, sh) = ((w as f32 * share) as usize, (h as f32 * share) as usize);
        let mut out = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let inside = x >= (w - sw) / 2 && x < (w + sw) / 2 && y >= (h - sh) / 2 && y < (h + sh) / 2;
                let [r, g, b] = if inside { subject } else { backdrop };
                out.extend([b, g, r, 255]);
            }
        }
        out
    }

    #[test]
    fn finds_the_real_colour_of_a_backdrop_behind_a_subject() {
        for backdrop in [[0, 255, 0], [22, 160, 70], [0, 71, 187], [200, 30, 190]] {
            let found = dominant_key(&frame(backdrop, [210, 170, 140], 0.5), 160, 90).unwrap();
            let [r, g, b] = backdrop.map(u32::from);
            assert_eq!(found.color, r << 16 | g << 8 | b, "{backdrop:?}");
            assert!((found.coverage - 0.75).abs() < 0.02);
            assert_eq!(found.border_coverage, 1.);
        }
    }

    #[test]
    fn an_uneven_cloth_gives_its_average_colour() {
        let mut pixels = frame([30, 170, 60], [40, 40, 40], 0.4);
        // Darker lower half, as a badly lit cloth.
        for (i, p) in pixels.chunks_exact_mut(4).enumerate() {
            if i / 160 >= 45 && p[1] == 170 {
                p.copy_from_slice(&[40, 130, 20, 255]);
            }
        }
        let found = dominant_key(&pixels, 160, 90).unwrap();
        let (r, g, b) = (found.color >> 16, (found.color >> 8) & 0xff, found.color & 0xff);
        assert!((20..=30).contains(&r) && (130..=170).contains(&g) && (40..=60).contains(&b));
        assert!(g > 140 && g < 160, "average of both halves, got {g}");
    }

    #[test]
    fn refuses_frames_without_a_backdrop() {
        // Grey room, black frame, transparent frame, wrong size.
        assert_eq!(dominant_key(&frame([128, 128, 128], [200, 60, 60], 0.3), 160, 90), None);
        assert_eq!(dominant_key(&frame([0, 0, 0], [0, 0, 0], 0.3), 160, 90), None);
        assert_eq!(dominant_key(&vec![0; 160 * 90 * 4], 160, 90), None);
        assert_eq!(dominant_key(&[0; 16], 160, 90), None);
        // A saturated subject in front of a neutral wall is not a backdrop.
        assert_eq!(dominant_key(&frame([230, 230, 225], [0, 200, 0], 0.6), 160, 90), None);
        // A green object that covers a quarter of the frame but not its borders.
        assert_eq!(dominant_key(&frame([90, 90, 90], [0, 220, 0], 0.5), 160, 90), None);
    }
}
