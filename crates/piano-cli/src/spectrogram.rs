//! Spectrogram of a signal as an image: time runs left to right, frequency
//! from 20 Hz at the bottom to 20 kHz at the top on a logarithmic axis.

use crate::{make_parent, Res};
use rustfft::num_complex::Complex;
use rustfft::FftPlanner;
use std::path::Path;

pub const HEIGHT: usize = 512;
const WINDOW: usize = 4096;
const MAX_WIDTH: usize = 1600;
const F_LOW: f64 = 20.0;
const F_HIGH: f64 = 20_000.0;
/// Range shown below the loudest point, dB.
const RANGE_DB: f32 = 100.0;

pub struct Image {
    pub width: usize,
    pub height: usize,
    /// RGB bytes, row by row from the top.
    pub rgb: Vec<u8>,
}

/// Frequency at the given distance from the top of the image, in rows.
fn frequency_at(rows_from_top: f64) -> f64 {
    F_LOW * (F_HIGH / F_LOW).powf(1.0 - rows_from_top / HEIGHT as f64)
}

/// Frequency at the middle of an image row.
#[allow(dead_code)] // the inverse of the image rows, used by the tests
pub fn row_frequency(row: usize) -> f64 {
    frequency_at(row as f64 + 0.5)
}

/// Black through violet, red and orange to pale yellow.
fn colour(t: f32) -> [u8; 3] {
    const STOPS: [[f32; 3]; 5] = [[0.0, 0.0, 0.0], [70.0, 15.0, 110.0], [190.0, 55.0, 80.0], [250.0, 150.0, 40.0], [255.0, 250.0, 200.0]];
    let x = t.clamp(0.0, 1.0) * 4.0;
    let i = (x as usize).min(3);
    let f = x - i as f32;
    std::array::from_fn(|c| (STOPS[i][c] + f * (STOPS[i + 1][c] - STOPS[i][c])).round() as u8)
}

pub fn image(signal: &[f32], sample_rate: u32) -> Image {
    let hop = (signal.len() / MAX_WIDTH).max(256);
    let width = signal.len().saturating_sub(WINDOW) / hop + 1;
    let nyquist = WINDOW / 2;
    let window: Vec<f32> = (0..WINDOW).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * (i as f32 + 0.5) / WINDOW as f32).cos()).collect();
    // The FFT bins that each row covers.
    let rows: Vec<(usize, usize)> = (0..HEIGHT)
        .map(|row| {
            let bin = |rows_from_top: f64| frequency_at(rows_from_top) * WINDOW as f64 / sample_rate as f64;
            let lo = bin(row as f64 + 1.0).floor() as usize;
            let hi = (bin(row as f64).ceil() as usize).max(lo + 1);
            (lo.min(nyquist), hi.min(nyquist))
        })
        .collect();

    let fft = FftPlanner::<f32>::new().plan_fft_forward(WINDOW);
    let mut buf = vec![Complex::new(0.0f32, 0.0); WINDOW];
    let mut level = vec![f32::MIN; width * HEIGHT];
    let mut top = -200.0f32;
    for col in 0..width {
        for (i, slot) in buf.iter_mut().enumerate() {
            *slot = Complex::new(signal.get(col * hop + i).copied().unwrap_or(0.0) * window[i], 0.0);
        }
        fft.process(&mut buf);
        for (row, &(lo, hi)) in rows.iter().enumerate() {
            if lo >= hi {
                continue; // above half the sample rate
            }
            let power = buf[lo..hi].iter().map(|c| c.norm_sqr()).fold(0.0f32, f32::max);
            let db = 10.0 * power.max(1.0e-30).log10();
            level[row * width + col] = db;
            top = top.max(db);
        }
    }
    let mut rgb = Vec::with_capacity(width * HEIGHT * 3);
    for db in &level {
        rgb.extend_from_slice(&colour(1.0 - (top - db) / RANGE_DB));
    }
    Image { width, height: HEIGHT, rgb }
}

pub fn save(path: &Path, image: &Image) -> Res<()> {
    make_parent(path)?;
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, image.width as u32, image.height as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&image.rgb)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f64) -> Vec<f32> {
        (0..48_000).map(|i| (0.5 * (2.0 * std::f64::consts::PI * freq * i as f64 / 48_000.0).sin()) as f32).collect()
    }

    #[test]
    fn a_steady_tone_is_a_bright_line_at_its_frequency() {
        let img = image(&sine(1000.0), 48_000);
        assert_eq!(img.height, HEIGHT);
        assert!(img.width > 100);
        assert_eq!(img.rgb.len(), img.width * img.height * 3);
        let brightness = |row: usize, col: usize| img.rgb[(row * img.width + col) * 3..][..3].iter().map(|v| *v as u32).sum::<u32>();
        let col = img.width / 2;
        let brightest = (0..HEIGHT).max_by_key(|row| brightness(*row, col)).unwrap();
        let f = row_frequency(brightest);
        assert!((f / 1000.0).log2().abs() < 0.08, "the brightest row is at {f:.0} Hz");
        assert!(brightness(HEIGHT - 1, col) < brightness(brightest, col) / 4, "20 Hz must be dark");
        assert!(row_frequency(0) > 19_000.0 && row_frequency(HEIGHT - 1) < 21.0);
    }

    #[test]
    fn silence_is_black() {
        let img = image(&vec![0.0f32; 48_000], 48_000);
        assert!(img.rgb.iter().all(|v| *v == 0));
    }

    #[test]
    fn writes_a_png_file() {
        let path = std::env::temp_dir().join(format!("piano-cli-{}-spectrogram.png", std::process::id()));
        save(&path, &image(&sine(440.0), 48_000)).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(&bytes[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    }
}
