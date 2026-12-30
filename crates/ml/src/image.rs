//! Canvas pixels to model input, and the model's mask back to a selection.

use photocraft_algo::segment::Sampler;
use photocraft_algo::selection::Region;
use photocraft_geom::Rect;

/// The model's square input and output side.
pub(crate) const SIZE: usize = 1024;
/// ImageNet statistics, which the model was trained with.
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];
/// The largest canvas a mask is built for (one byte per pixel).
const MAX_PIXELS: u64 = 1 << 30;
/// Coverage below this is the model's noise, not a soft edge.
const NOISE: u8 = 8;
/// Output rows resampled per canvas read, so a large canvas is never held whole.
const BAND: usize = 64;

/// One output sample's source pixels and their weights: a triangle filter as wide as the scale,
/// so shrinking averages every pixel and enlarging is bilinear.
fn taps(out: usize, outputs: usize, inputs: usize) -> (usize, Vec<f32>) {
    let scale = inputs as f64 / outputs as f64;
    let center = (out as f64 + 0.5) * scale;
    let radius = scale.max(1.0);
    let first = ((center - radius).floor().max(0.0) as usize).min(inputs.saturating_sub(1));
    let last = ((center + radius).ceil() as usize).clamp(first + 1, inputs.max(first + 1));
    let mut weights: Vec<f32> = (first..last).map(|i| (1.0 - ((i as f64 + 0.5 - center) / radius).abs()).max(0.0) as f32).collect();
    let sum: f32 = weights.iter().sum();
    if sum > 0.0 {
        weights.iter_mut().for_each(|w| *w /= sum);
    }
    (first, weights)
}

/// `canvas` resized to the model's input: planar RGB, normalised. Transparent pixels show white.
pub(crate) fn model_input(pixels: &dyn Sampler, canvas: Rect) -> Result<Vec<f32>, String> {
    let (width, height) = (canvas.width() as usize, canvas.height() as usize);
    if width as u64 * height as u64 > MAX_PIXELS {
        return Err("the canvas is too large for the subject model".into());
    }
    let columns: Vec<_> = (0..SIZE).map(|x| taps(x, SIZE, width)).collect();
    let mut out = vec![0.0; 3 * SIZE * SIZE];
    for band in (0..SIZE).step_by(BAND) {
        let rows: Vec<_> = (band..band + BAND).map(|y| taps(y, SIZE, height)).collect();
        let top = rows.first().map_or(0, |r| r.0);
        let bottom = rows.last().map_or(0, |r| r.0 + r.1.len());
        let source = pixels.rgba(Rect::new(canvas.x0, canvas.y0 + top as i32, canvas.x1, canvas.y0 + bottom as i32));
        // Shrink each source row once, then combine rows.
        let narrow: Vec<Vec<[f32; 3]>> = source
            .chunks_exact(width)
            .map(|row| {
                columns
                    .iter()
                    .map(|(first, weights)| {
                        let mut sum = [0.0f32; 3];
                        for (px, w) in row.iter().skip(*first).zip(weights) {
                            let alpha = px[3].clamp(0.0, 1.0);
                            for (s, v) in sum.iter_mut().zip(px) {
                                *s += w * (v.clamp(0.0, 1.0) * alpha + 1.0 - alpha);
                            }
                        }
                        sum
                    })
                    .collect()
            })
            .collect();
        for (y, (first, weights)) in (band..).zip(&rows) {
            for x in 0..SIZE {
                let mut sum = [0.0f32; 3];
                for (row, w) in narrow.iter().skip(first - top).zip(weights) {
                    if let Some(px) = row.get(x) {
                        sum.iter_mut().zip(px).for_each(|(s, v)| *s += w * v);
                    }
                }
                for (c, ((v, mean), std)) in sum.into_iter().zip(MEAN).zip(STD).enumerate() {
                    if let Some(o) = out.get_mut((c * SIZE + y) * SIZE + x) {
                        *o = (v - mean) / std;
                    }
                }
            }
        }
    }
    Ok(out)
}

/// The mask scaled back to `canvas`, limited by the pixels' own alpha, cropped to what it covers.
/// `None` when nothing is more likely subject than not.
pub(crate) fn region(mask: &[f32], pixels: &dyn Sampler, canvas: Rect) -> Result<Option<Region>, String> {
    let (width, height) = (canvas.width() as usize, canvas.height() as usize);
    if width as u64 * height as u64 > MAX_PIXELS {
        return Err("the canvas is too large for the subject model".into());
    }
    let at = |x: usize, y: usize| mask.get(y * SIZE + x).copied().unwrap_or(0.0).clamp(0.0, 1.0);
    // The two mask samples around an output pixel's centre, and the second one's weight.
    let around = |out: usize, outputs: usize| {
        let pos = ((out as f32 + 0.5) * SIZE as f32 / outputs as f32 - 0.5).clamp(0.0, (SIZE - 1) as f32);
        let low = pos as usize;
        (low, (low + 1).min(SIZE - 1), pos - low as f32)
    };
    let columns: Vec<_> = (0..width).map(|x| around(x, width)).collect();
    let mut full = vec![0u8; width * height];
    let (mut x0, mut y0, mut x1, mut y1) = (width, height, 0, 0);
    let mut found = false;
    for (band, rows) in full.chunks_mut(width * BAND).enumerate() {
        let top = band * BAND;
        let count = rows.len() / width;
        let source = pixels.rgba(Rect::new(canvas.x0, canvas.y0 + top as i32, canvas.x1, canvas.y0 + (top + count) as i32));
        for ((y, row), alpha) in (top..).zip(rows.chunks_exact_mut(width)).zip(source.chunks_exact(width)) {
            let (upper, lower, fy) = around(y, height);
            for ((x, value), (&(left, right, fx), px)) in row.iter_mut().enumerate().zip(columns.iter().zip(alpha)) {
                let a = at(left, upper) * (1.0 - fx) + at(right, upper) * fx;
                let b = at(left, lower) * (1.0 - fx) + at(right, lower) * fx;
                let coverage = ((a * (1.0 - fy) + b * fy) * px[3].clamp(0.0, 1.0) * 255.0).round() as u8;
                if coverage >= NOISE {
                    *value = coverage;
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
                    found |= coverage >= 128;
                }
            }
        }
    }
    if !found {
        return Ok(None);
    }
    let mask = full.chunks_exact(width).skip(y0).take(y1 - y0).flat_map(|row| row.iter().skip(x0).take(x1 - x0).copied()).collect();
    let bbox = Rect::new(canvas.x0 + x0 as i32, canvas.y0 + y0 as i32, canvas.x0 + x1 as i32, canvas.y0 + y1 as i32);
    Ok(Some(Region { bbox, mask }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Red left half, blue right half; `opaque` picks which pixels have alpha.
    struct Halves(Rect, fn(i32) -> bool);

    impl Sampler for Halves {
        fn rgba(&self, r: Rect) -> Vec<[f32; 4]> {
            let mid = (self.0.x0 + self.0.x1) / 2;
            (r.y0..r.y1)
                .flat_map(|y| (r.x0..r.x1).map(move |x| (x, y)))
                .map(|(x, y)| {
                    let a = if (self.1)(y) { 1.0 } else { 0.0 };
                    if x < mid { [1.0, 0.0, 0.0, a] } else { [0.0, 0.0, 1.0, a] }
                })
                .collect()
        }
    }

    fn left_half() -> Vec<f32> {
        (0..SIZE * SIZE).map(|i| if i % SIZE < SIZE / 2 { 1.0 } else { 0.0 }).collect()
    }

    #[test]
    fn input_keeps_the_layout_when_shrinking_and_enlarging() {
        for (w, h) in [(3000, 700), (40, 30)] {
            let canvas = Rect::new(-5, 7, -5 + w, 7 + h);
            let input = model_input(&Halves(canvas, |_| true), canvas).unwrap();
            let (red, blue) = input.split_at(SIZE * SIZE);
            let blue = &blue[SIZE * SIZE..];
            for y in [0, SIZE / 2, SIZE - 1] {
                assert!(red[y * SIZE] > blue[y * SIZE], "left is red at {w}x{h}");
                assert!(red[y * SIZE + SIZE - 1] < blue[y * SIZE + SIZE - 1], "right is blue at {w}x{h}");
            }
        }
    }

    #[test]
    fn mask_maps_back_to_the_canvas_and_stops_at_transparency() {
        let canvas = Rect::new(10, 20, 210, 320);
        let found = region(&left_half(), &Halves(canvas, |y| y < 100), canvas).unwrap().unwrap();
        assert_eq!((found.bbox.x0, found.bbox.y0, found.bbox.y1), (10, 20, 100));
        assert!(found.bbox.x1 > 105 && found.bbox.x1 < 115);
        assert_eq!(found.mask.len(), found.bbox.width() as usize * found.bbox.height() as usize);
    }

    #[test]
    fn an_uncertain_mask_selects_nothing() {
        let canvas = Rect::new(0, 0, 64, 64);
        assert!(region(&vec![0.3; SIZE * SIZE], &Halves(canvas, |_| true), canvas).unwrap().is_none());
    }
}
