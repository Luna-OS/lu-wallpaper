//! Turns recorded sound into the 128 values that `livelyAudioListener` receives.

use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex};
use std::sync::Arc;

pub const BINS: usize = 128;
/// Lively's analysis has one bin per 20 Hz, visualisers are tuned to that.
const BIN_WIDTH: usize = 20;
const SILENCE: f32 = 1e-5;

pub struct Analyzer {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    /// Ring buffer with the latest mono samples.
    samples: Vec<f32>,
    position: usize,
    input: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    previous: [f32; BINS],
    silent: bool,
}

impl Analyzer {
    pub fn new(sample_rate: u32) -> Self {
        // Even length, otherwise the last bin is special.
        let len = ((sample_rate as usize / BIN_WIDTH).max(BINS * 2 + 2)).next_multiple_of(2);
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(len);
        let window = (0..len)
            .map(|i| {
                let phase = i as f32 / len as f32 * std::f32::consts::TAU;
                // Hann window. It halves the amplitude, hence 1.0 instead of 0.5.
                1.0 - phase.cos()
            })
            .collect();
        Self {
            window,
            samples: vec![0.0; len],
            position: 0,
            input: fft.make_input_vec(),
            spectrum: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
            previous: [0.0; BINS],
            silent: true,
        }
    }

    /// Adds interleaved samples.
    pub fn push(&mut self, interleaved: &[f32], channels: usize) {
        for frame in interleaved.chunks_exact(channels.max(1)) {
            self.samples[self.position] = frame.iter().sum::<f32>() / frame.len() as f32;
            self.position = (self.position + 1) % self.samples.len();
        }
    }

    pub fn push_silence(&mut self, frames: usize) {
        for _ in 0..frames.min(self.samples.len()) {
            self.samples[self.position] = 0.0;
            self.position = (self.position + 1) % self.samples.len();
        }
    }

    /// Current spectrum, `None` while it stays silent so nobody has to be woken up.
    pub fn analyze(&mut self) -> Option<[f32; BINS]> {
        let len = self.samples.len();
        let loud = self.samples.iter().any(|s| s.abs() > SILENCE);
        if !loud {
            // Report the silence itself exactly once.
            self.previous = [0.0; BINS];
            return (!std::mem::replace(&mut self.silent, true)).then_some([0.0; BINS]);
        }
        self.silent = false;
        let (new, old) = self.samples.split_at(self.position);
        for ((out, sample), w) in self
            .input
            .iter_mut()
            .zip(old.iter().chain(new))
            .zip(&self.window)
        {
            *out = sample * w;
        }
        // Only fails for wrong buffer sizes, which come from the plan itself.
        if self
            .fft
            .process_with_scratch(&mut self.input, &mut self.spectrum, &mut self.scratch)
            .is_err()
        {
            return None;
        }
        let scale = (2.0 / len as f32).sqrt();
        let current: [f32; BINS] = std::array::from_fn(|i| self.spectrum[i].norm() * scale);
        // Average over time and with the neighbour below, like Lively does.
        let mean: [f32; BINS] = std::array::from_fn(|i| (current[i] + self.previous[i]) / 2.0);
        self.previous = current;
        Some(std::array::from_fn(|i| {
            let below = if i > 0 { mean[i - 1] } else { 0.0 };
            (mean[i] + below) / 4.0
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, hz: f32, amplitude: f32) -> Vec<f32> {
        (0..rate / 5)
            .flat_map(|i| {
                let s = (i as f32 / rate as f32 * hz * std::f32::consts::TAU).sin() * amplitude;
                [s, s]
            })
            .collect()
    }

    #[test]
    fn tone_ends_up_in_the_right_bin() {
        for rate in [44_100, 48_000, 96_000] {
            let mut a = Analyzer::new(rate);
            a.push(&tone(rate, 440.0, 0.5), 2);
            a.analyze();
            let bins = a.analyze().unwrap();
            let peak = (0..BINS)
                .max_by(|&x, &y| bins[x].total_cmp(&bins[y]))
                .unwrap();
            assert!((22..=23).contains(&peak), "{rate} Hz: bin {peak}");
            assert!(bins[60] < bins[peak] / 100.0);
        }
    }

    #[test]
    fn volume_matches_lively() {
        // Lively: |FFT| / sqrt(4800) of 4800 interleaved samples, then the average / 2.
        let mut a = Analyzer::new(48_000);
        a.push(&tone(48_000, 440.0, 1.0), 2);
        a.analyze();
        let peak = a.analyze().unwrap().into_iter().fold(0.0, f32::max);
        let expected = 4800f32.sqrt() / 2.0 / 4.0;
        assert!((peak / expected - 1.0).abs() < 0.6, "{peak} vs {expected}");
    }

    #[test]
    fn silence_is_reported_once() {
        let mut a = Analyzer::new(48_000);
        assert!(a.analyze().is_none());
        a.push(&tone(48_000, 100.0, 0.1), 2);
        assert!(a.analyze().is_some());
        a.push_silence(100_000);
        assert_eq!(a.analyze(), Some([0.0; BINS]));
        assert!(a.analyze().is_none());
    }
}
