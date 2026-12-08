//! Template matching for visual workflows, as the Python app's visual_images.py: the game
//! capture is scaled to the workflow's reference size, then searched for the template by RGB
//! RMS distance. The cross term comes from FFTs, so memory stays bounded.

use image::RgbImage;
use rustfft::FftPlanner;
use rustfft::num_complex::Complex32;

use crate::{Error, Result};

pub const MAX_PIXELS: u64 = 16_000_000;

/// Where a template was found, in reference coordinates (the template's center).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Detection {
    pub x: f64,
    pub y: f64,
    pub score: f64,
}

fn pixels(width: u32, height: u32) -> u64 {
    u64::from(width) * u64::from(height)
}

/// Resample one axis with PIL's bilinear filter (antialiased when shrinking), reading the
/// source span [start, start + length).
fn coefficients(start: f64, length: f64, out: usize, size: usize) -> Vec<(usize, Vec<f32>)> {
    let scale = length / out as f64;
    let filterscale = scale.max(1.0);
    let support = filterscale;
    (0..out)
        .map(|i| {
            let center = start + (i as f64 + 0.5) * scale;
            let low = ((center - support + 0.5).floor().max(0.0)) as usize;
            let high = (((center + support + 0.5).floor()) as usize).min(size);
            let mut weights: Vec<f32> = (low..high)
                .map(|x| {
                    let t = ((x as f64 - center + 0.5) / filterscale).abs();
                    if t < 1.0 { (1.0 - t) as f32 } else { 0.0 }
                })
                .collect();
            let total: f32 = weights.iter().sum();
            if total > 0.0 {
                weights.iter_mut().for_each(|w| *w /= total);
            }
            (low, weights)
        })
        .collect()
}

/// Scale the centered content of `image` that has the reference aspect ratio to exactly the
/// reference size, as login.map_point maps reference points into the window.
pub fn normalize(image: &RgbImage, width: i64, height: i64) -> Result<RgbImage> {
    if width < 1 || height < 1 || (width as u64).saturating_mul(height as u64) > MAX_PIXELS {
        return Err(Error::msg("Invalid or excessively large reference geometry."));
    }
    if image.width() < 1 || image.height() < 1 || pixels(image.width(), image.height()) > MAX_PIXELS {
        return Err(Error::msg("Image is too large or empty."));
    }
    let (iw, ih) = (f64::from(image.width()), f64::from(image.height()));
    let scale = (iw / width as f64).min(ih / height as f64);
    let (cw, ch) = (width as f64 * scale, height as f64 * scale);
    let (left, top) = ((iw - cw) / 2.0, (ih - ch) / 2.0);
    let (width, height) = (width as usize, height as usize);
    let columns = coefficients(left, cw, width, image.width() as usize);
    let rows = coefficients(top, ch, height, image.height() as usize);
    let first = rows.iter().map(|(low, _)| *low).min().unwrap_or(0);
    let last = rows.iter().map(|(low, w)| low + w.len()).max().unwrap_or(0);
    let source = image.as_raw();
    let stride = image.width() as usize * 3;
    // Horizontal pass over the rows the vertical pass reads.
    let mut horizontal = vec![0f32; (last - first) * width * 3];
    for y in first..last {
        let row = &source[y * stride..(y + 1) * stride];
        let out = &mut horizontal[(y - first) * width * 3..(y - first + 1) * width * 3];
        for (x, (low, weights)) in columns.iter().enumerate() {
            let mut sum = [0f32; 3];
            for (k, w) in weights.iter().enumerate() {
                let p = (low + k) * 3;
                sum[0] += f32::from(row[p]) * w;
                sum[1] += f32::from(row[p + 1]) * w;
                sum[2] += f32::from(row[p + 2]) * w;
            }
            out[x * 3..x * 3 + 3].copy_from_slice(&sum);
        }
    }
    let mut result = vec![0u8; width * height * 3];
    for (y, (low, weights)) in rows.iter().enumerate() {
        for x in 0..width * 3 {
            let mut sum = 0f32;
            for (k, w) in weights.iter().enumerate() {
                sum += horizontal[(low + k - first) * width * 3 + x] * w;
            }
            result[y * width * 3 + x] = sum.round().clamp(0.0, 255.0) as u8;
        }
    }
    RgbImage::from_raw(width as u32, height as u32, result).ok_or_else(|| Error::msg("Image is too large or empty."))
}

/// The next length at least `n` with only 2, 3 and 5 as factors: fast for the FFT.
fn fast_length(n: usize) -> usize {
    let mut m = n.max(1);
    loop {
        let mut r = m;
        for f in [2, 3, 5] {
            while r.is_multiple_of(f) {
                r /= f;
            }
        }
        if r == 1 {
            return m;
        }
        m += 1;
    }
}

/// A 2-D FFT over a row-major (rows × columns) buffer, done as row FFTs, a transpose and
/// row FFTs again. The result is left transposed (columns × rows).
struct Fft2 {
    rows: usize,
    columns: usize,
    row: std::sync::Arc<dyn rustfft::Fft<f32>>,
    column: std::sync::Arc<dyn rustfft::Fft<f32>>,
    row_inverse: std::sync::Arc<dyn rustfft::Fft<f32>>,
    column_inverse: std::sync::Arc<dyn rustfft::Fft<f32>>,
}

fn transpose(input: &[Complex32], rows: usize, columns: usize) -> Vec<Complex32> {
    let mut out = vec![Complex32::default(); input.len()];
    for r in 0..rows {
        for c in 0..columns {
            out[c * rows + r] = input[r * columns + c];
        }
    }
    out
}

impl Fft2 {
    fn new(rows: usize, columns: usize) -> Self {
        let mut planner = FftPlanner::new();
        Fft2 {
            rows,
            columns,
            row: planner.plan_fft_forward(columns),
            column: planner.plan_fft_forward(rows),
            row_inverse: planner.plan_fft_inverse(columns),
            column_inverse: planner.plan_fft_inverse(rows),
        }
    }

    fn forward(&self, mut data: Vec<Complex32>) -> Vec<Complex32> {
        self.row.process(&mut data);
        let mut data = transpose(&data, self.rows, self.columns);
        self.column.process(&mut data);
        data
    }

    fn inverse(&self, mut data: Vec<Complex32>) -> Vec<Complex32> {
        self.column_inverse.process(&mut data);
        let mut data = transpose(&data, self.columns, self.rows);
        self.row_inverse.process(&mut data);
        data
    }
}

/// Best RGB RMS similarity of `template` in `image` (optionally scaled to the reference size
/// and limited to `region` = x, y, width, height); None below `threshold`.
pub fn find(
    image: &RgbImage,
    template: &RgbImage,
    region: Option<[i64; 4]>,
    threshold: f64,
    reference: Option<(i64, i64)>,
) -> Result<Option<Detection>> {
    if pixels(template.width(), template.height()) > MAX_PIXELS {
        return Err(Error::msg("Template is too large; use a smaller template or search region."));
    }
    if !threshold.is_finite() || !(0.0..=1.0).contains(&threshold) {
        return Err(Error::msg("Threshold must be between zero and one."));
    }
    let normalized;
    let mut image = image;
    if let Some((width, height)) = reference {
        normalized = normalize(image, width, height)?;
        image = &normalized;
    }
    if pixels(image.width(), image.height()) > MAX_PIXELS {
        return Err(Error::msg("Image is too large."));
    }
    let (mut ox, mut oy, mut big_w, mut big_h) = (0usize, 0usize, image.width() as usize, image.height() as usize);
    if let Some([x, y, w, h]) = region {
        if x.min(y) < 0 || w.min(h) < 1 || x + w > big_w as i64 || y + h > big_h as i64 {
            return Err(Error::msg("Search region is outside reference geometry."));
        }
        (ox, oy, big_w, big_h) = (x as usize, y as usize, w as usize, h as usize);
    }
    let (w, h) = (template.width() as usize, template.height() as usize);
    if h > big_h || w > big_w || w == 0 || h == 0 {
        return Ok(None);
    }
    if big_h * big_w > 4_000_000 {
        return Err(Error::msg("Search area exceeds four million pixels; select a smaller region."));
    }
    let (shape_h, shape_w) = (big_h + h - 1, big_w + w - 1);
    if shape_h * shape_w > 5_000_000 {
        return Err(Error::msg("FFT search is too large; select a smaller search region or template."));
    }
    let (fh, fw) = (fast_length(shape_h), fast_length(shape_w));
    let fft = Fft2::new(fh, fw);
    let source = image.as_raw();
    let stride = image.width() as usize * 3;
    let value = |x: usize, y: usize, c: usize| f32::from(source[(oy + y) * stride + (ox + x) * 3 + c]) / 255.0;
    let tpl = template.as_raw();
    let tvalue = |x: usize, y: usize, c: usize| f32::from(tpl[(y * w + x) * 3 + c]) / 255.0;
    let mut sum: Option<Vec<Complex32>> = None;
    for c in 0..3 {
        let mut a = vec![Complex32::default(); fh * fw];
        for y in 0..big_h {
            for x in 0..big_w {
                a[y * fw + x].re = value(x, y, c);
            }
        }
        let mut b = vec![Complex32::default(); fh * fw];
        for y in 0..h {
            for x in 0..w {
                // Flipped: convolution with the flipped template is correlation.
                b[(h - 1 - y) * fw + (w - 1 - x)].re = tvalue(x, y, c);
            }
        }
        let a = fft.forward(a);
        let b = fft.forward(b);
        match &mut sum {
            None => sum = Some(a.iter().zip(&b).map(|(p, q)| p * q).collect()),
            Some(total) => total.iter_mut().zip(a.iter().zip(&b)).for_each(|(t, (p, q))| *t += p * q),
        }
    }
    let conv = fft.inverse(sum.unwrap_or_default());
    let norm = (fh * fw) as f64;
    // Squared image sums over every template-sized window, from an integral image.
    let iw = big_w + 1;
    let mut integral = vec![0f64; (big_h + 1) * iw];
    for y in 0..big_h {
        let mut row = 0f64;
        for x in 0..big_w {
            let mut s = 0f64;
            for c in 0..3 {
                let v = f64::from(value(x, y, c));
                s += v * v;
            }
            row += s;
            integral[(y + 1) * iw + x + 1] = integral[y * iw + x + 1] + row;
        }
    }
    let mut template_squares = 0f64;
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                let v = f64::from(tvalue(x, y, c));
                template_squares += v * v;
            }
        }
    }
    let mut best = (f64::INFINITY, 0usize, 0usize);
    for iy in 0..=big_h - h {
        for ix in 0..=big_w - w {
            let squares = integral[(iy + h) * iw + ix + w] - integral[iy * iw + ix + w] - integral[(iy + h) * iw + ix]
                + integral[iy * iw + ix];
            let cross = f64::from(conv[(iy + h - 1) * fw + ix + w - 1].re) / norm;
            let error = (squares + template_squares - 2.0 * cross).max(0.0);
            if error < best.0 {
                best = (error, ix, iy);
            }
        }
    }
    let (error, ix, iy) = best;
    let score = 1.0 - (error / (h * w * 3) as f64).sqrt();
    Ok((score >= threshold).then(|| Detection {
        x: (ox + ix) as f64 + w as f64 / 2.0,
        y: (oy + iy) as f64 + h as f64 / 2.0,
        score,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(width: u32, height: u32, seed: u32) -> RgbImage {
        let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
        RgbImage::from_fn(width, height, |_, _| {
            let mut next = || {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                (state & 0xff) as u8
            };
            image::Rgb([next(), next(), next()])
        })
    }

    fn crop(image: &RgbImage, x: u32, y: u32, w: u32, h: u32) -> RgbImage {
        image::imageops::crop_imm(image, x, y, w, h).to_image()
    }

    #[test]
    fn finds_an_exact_template() {
        let image = noise(120, 80, 7);
        let template = crop(&image, 37, 21, 16, 12);
        let found = find(&image, &template, None, 0.9, None).unwrap().unwrap();
        assert_eq!((found.x, found.y), (37.0 + 8.0, 21.0 + 6.0));
        assert!(found.score > 0.999, "{}", found.score);
    }

    #[test]
    fn searches_inside_a_region_and_reports_full_coordinates() {
        let image = noise(100, 100, 3);
        let template = crop(&image, 60, 50, 10, 10);
        let found = find(&image, &template, Some([40, 40, 40, 40]), 0.9, None).unwrap().unwrap();
        assert_eq!((found.x, found.y), (65.0, 55.0));
        // The match lies outside this region.
        assert!(find(&image, &template, Some([0, 0, 40, 40]), 0.9, None).unwrap().is_none());
        assert!(find(&image, &template, Some([90, 90, 20, 20]), 0.9, None).is_err());
    }

    #[test]
    fn a_different_image_is_no_match() {
        let image = noise(64, 64, 1);
        let template = noise(8, 8, 99);
        assert!(find(&image, &template, None, 0.9, None).unwrap().is_none());
        assert!(find(&image, &template, None, 0.0, None).unwrap().is_some());
        assert!(find(&image, &noise(80, 8, 2), None, 0.5, None).unwrap().is_none());
    }

    #[test]
    fn normalize_keeps_the_reference_size_and_drops_letterboxing() {
        let image = noise(40, 30, 5);
        assert_eq!(normalize(&image, 40, 30).unwrap(), image);
        // A 16:9 picture centered in a taller window: the black bars are cut off.
        let mut boxed = RgbImage::new(32, 28);
        image::imageops::replace(&mut boxed, &RgbImage::from_pixel(32, 18, image::Rgb([200, 10, 10])), 0, 5);
        let scaled = normalize(&boxed, 16, 9).unwrap();
        assert_eq!(scaled.dimensions(), (16, 9));
        // The middle row reads only picture rows (edge rows blend a little bar, as in PIL).
        assert!((0..16).all(|x| scaled.get_pixel(x, 4).0 == [200, 10, 10]));
        assert!(normalize(&image, 0, 10).is_err());
    }

    #[test]
    fn matching_after_normalizing_a_scaled_capture() {
        let reference = image::imageops::resize(&noise(16, 9, 11), 64, 36, image::imageops::FilterType::Nearest);
        let big = image::imageops::resize(&reference, 128, 72, image::imageops::FilterType::Nearest);
        let template = crop(&reference, 20, 10, 12, 8);
        let found = find(&big, &template, None, 0.8, Some((64, 36))).unwrap().unwrap();
        assert_eq!((found.x, found.y), (26.0, 14.0));
    }

    #[test]
    fn fast_lengths() {
        assert_eq!(fast_length(7), 8);
        assert_eq!(fast_length(11), 12);
        assert_eq!(fast_length(97), 100);
    }
}
