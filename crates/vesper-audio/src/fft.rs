use std::f32::consts::TAU;
use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

/// FFT window size in mono samples (~10.7 ms at 48 kHz — low latency & crisp bass resolution).
pub const FFT_SIZE: usize = 512;
const FFT_MASK: usize = FFT_SIZE - 1;
const HALF_FFT: usize = FFT_SIZE / 2;

/// Number of logarithmically spaced frequency bands exposed to WGSL audio-reactive shaders.
pub const SPECTRUM_BANDS: usize = 16;

/// Smoothed real-time audio reactivity snapshot shared between WASAPI capture and `wgpu`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AudioSpectrum {
    pub level: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub bands: [f32; SPECTRUM_BANDS],
}

/// Real-time Hann-windowed spectrum analyzer using an N/2 complex-packed real-to-complex FFT
/// (~2× faster than full complex FFT), cached logarithmic band bin tables, and squared-magnitude
/// peak detection (1 `sqrt()` per band instead of per bin).
pub struct SpectrumAnalyzer {
    half_fft: Arc<dyn Fft<f32>>,
    window: [f32; FFT_SIZE],
    twiddles: [Complex<f32>; HALF_FFT / 2],
    ring: [f32; FFT_SIZE],
    write_pos: usize,
    scratch: Vec<Complex<f32>>,
    packed: [Complex<f32>; HALF_FFT],
    mag_sq: [f32; HALF_FFT],
    cached_sample_rate: u32,
    band_ranges: [(usize, usize, f32); SPECTRUM_BANDS],
    current: AudioSpectrum,
}

impl SpectrumAnalyzer {
    pub fn new() -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let half_fft = planner.plan_fft_forward(HALF_FFT);
        let scratch_len = half_fft.get_inplace_scratch_len();

        let mut window = [0.0_f32; FFT_SIZE];
        for (i, slot) in window.iter_mut().enumerate() {
            *slot = 0.5 * (1.0 - (TAU * i as f32 / (FFT_SIZE - 1) as f32).cos());
        }

        // Precompute W_N^k = exp(-i * 2πk / N) for k in 0..(N/4).
        let mut twiddles = [Complex::new(0.0, 0.0); HALF_FFT / 2];
        for (k, slot) in twiddles.iter_mut().enumerate() {
            let angle = -TAU * (k as f32) / (FFT_SIZE as f32);
            let (s, c) = angle.sin_cos();
            *slot = Complex::new(c, s);
        }

        let mut analyzer = Self {
            half_fft,
            window,
            twiddles,
            ring: [0.0; FFT_SIZE],
            write_pos: 0,
            scratch: vec![Complex::new(0.0, 0.0); scratch_len],
            packed: [Complex::new(0.0, 0.0); HALF_FFT],
            mag_sq: [0.0; HALF_FFT],
            cached_sample_rate: 0,
            band_ranges: [(1, 2, 1.0); SPECTRUM_BANDS],
            current: AudioSpectrum::default(),
        };
        analyzer.ensure_band_ranges(48_000);
        analyzer
    }

    pub fn current(&self) -> AudioSpectrum {
        self.current
    }

    /// Reset all smoothed levels and ring history to zero (e.g. when suspended).
    pub fn reset(&mut self) {
        self.ring.fill(0.0);
        self.write_pos = 0;
        self.current = AudioSpectrum::default();
    }

    /// Gently decay spectrum values toward zero when the audio stream is silent.
    pub fn decay_silence(&mut self) {
        let decay = 0.84;
        self.current.level *= decay;
        self.current.bass *= decay;
        self.current.mid *= decay;
        self.current.treble *= decay;
        for b in &mut self.current.bands {
            *b *= decay;
        }
        if self.current.level < 1e-4 {
            self.current = AudioSpectrum::default();
        }
    }

    fn ensure_band_ranges(&mut self, sample_rate_hz: u32) {
        let sr = sample_rate_hz.max(8_000);
        if self.cached_sample_rate == sr {
            return;
        }
        self.cached_sample_rate = sr;

        let hz_per_bin = (sr as f32) / (FFT_SIZE as f32);
        let min_hz = 35.0_f32;
        let max_hz = (sr as f32 * 0.45).min(14_000.0).max(1_000.0);
        let log_ratio = (max_hz / min_hz).ln();

        for (band_idx, slot) in self.band_ranges.iter_mut().enumerate() {
            let f0 = min_hz * (log_ratio * (band_idx as f32 / SPECTRUM_BANDS as f32)).exp();
            let f1 =
                min_hz * (log_ratio * ((band_idx + 1) as f32 / SPECTRUM_BANDS as f32)).exp();
            let b0 = ((f0 / hz_per_bin).floor() as usize).clamp(1, HALF_FFT - 1);
            let b1 = ((f1 / hz_per_bin).ceil() as usize).clamp(b0 + 1, HALF_FFT);
            let boost = 1.0 + (band_idx as f32 / SPECTRUM_BANDS as f32) * 1.4;
            *slot = (b0, b1, boost);
        }
    }

    /// Push mono audio samples (`-1.0..=1.0`) and recompute the smoothed FFT spectrum.
    pub fn push_samples(&mut self, samples: &[f32], sample_rate_hz: u32) -> AudioSpectrum {
        if samples.is_empty() {
            self.decay_silence();
            return self.current;
        }

        self.ensure_band_ranges(sample_rate_hz);

        // If the incoming batch is >= FFT_SIZE, only the last FFT_SIZE samples affect the window.
        let tail = if samples.len() >= FFT_SIZE {
            &samples[samples.len() - FFT_SIZE..]
        } else {
            samples
        };
        let first_len = tail.len().min(FFT_SIZE - self.write_pos);
        self.ring[self.write_pos..self.write_pos + first_len].copy_from_slice(&tail[..first_len]);
        let rem = tail.len() - first_len;
        if rem > 0 {
            self.ring[..rem].copy_from_slice(&tail[first_len..]);
        }
        self.write_pos = (self.write_pos + tail.len()) & FFT_MASK;

        // Pack real Hann-windowed samples in chronological order as even/odd complex pairs
        // z[k] = (x[2k], x[2k+1]) for an N/2 real-to-complex FFT.
        let mut rms_acc = 0.0_f32;
        let wp = self.write_pos;
        for k in 0..HALF_FFT {
            let i0 = 2 * k;
            let i1 = i0 + 1;
            let s0 = self.ring[(wp + i0) & FFT_MASK];
            let s1 = self.ring[(wp + i1) & FFT_MASK];
            rms_acc += s0 * s0 + s1 * s1;
            self.packed[k] = Complex::new(s0 * self.window[i0], s1 * self.window[i1]);
        }

        self.half_fft
            .process_with_scratch(&mut self.packed, &mut self.scratch);

        // Unpack N/2 complex spectrum into squared magnitudes for bins 0..HALF_FFT.
        let z0 = self.packed[0];
        let dc = z0.re + z0.im;
        self.mag_sq[0] = dc * dc;

        let quarter = HALF_FFT / 2;
        let z_mid = self.packed[quarter];
        self.mag_sq[quarter] = z_mid.re * z_mid.re + z_mid.im * z_mid.im;

        for k in 1..quarter {
            let zk = self.packed[k];
            let zmk = self.packed[HALF_FFT - k];
            let even_re = 0.5 * (zk.re + zmk.re);
            let even_im = 0.5 * (zk.im - zmk.im);
            let odd_re = 0.5 * (zk.im + zmk.im);
            let odd_im = -0.5 * (zk.re - zmk.re);

            let tw = self.twiddles[k];
            let tw_odd_re = tw.re * odd_re - tw.im * odd_im;
            let tw_odd_im = tw.re * odd_im + tw.im * odd_re;

            let xk_re = even_re + tw_odd_re;
            let xk_im = even_im + tw_odd_im;
            self.mag_sq[k] = xk_re * xk_re + xk_im * xk_im;

            let xmk_re = even_re - tw_odd_re;
            let xmk_im = even_im - tw_odd_im;
            self.mag_sq[HALF_FFT - k] = xmk_re * xmk_re + xmk_im * xmk_im;
        }

        let norm_scale = 2.0 / (FFT_SIZE as f32);
        let mut target_bands = [0.0_f32; SPECTRUM_BANDS];
        for (slot, &(b0, b1, boost)) in target_bands.iter_mut().zip(self.band_ranges.iter()) {
            let mut peak_sq = 0.0_f32;
            for &m2 in &self.mag_sq[b0..b1] {
                if m2 > peak_sq {
                    peak_sq = m2;
                }
            }
            let peak = peak_sq.sqrt() * norm_scale;
            // Perceptual log compression to [0.0, 1.0] with gentle high-frequency lift.
            let compressed = (peak * boost * 6.5).ln_1p() / 2.2;
            *slot = compressed.clamp(0.0, 1.0);
        }

        let target_bass = band_energy(&target_bands[0..4]);
        let target_mid = band_energy(&target_bands[4..11]);
        let target_treble = band_energy(&target_bands[11..16]);
        let rms = (rms_acc / FFT_SIZE as f32).sqrt();
        let target_level = (rms * 3.2).clamp(0.0, 1.0);

        // Fast attack, smooth release for pleasing visual motion.
        self.current.level = smooth(self.current.level, target_level);
        self.current.bass = smooth(self.current.bass, target_bass);
        self.current.mid = smooth(self.current.mid, target_mid);
        self.current.treble = smooth(self.current.treble, target_treble);
        for i in 0..SPECTRUM_BANDS {
            self.current.bands[i] = smooth(self.current.bands[i], target_bands[i]);
        }

        self.current
    }
}

impl Default for SpectrumAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

fn band_energy(slice: &[f32]) -> f32 {
    if slice.is_empty() {
        return 0.0;
    }
    let avg = slice.iter().sum::<f32>() / slice.len() as f32;
    let peak = slice.iter().copied().fold(0.0_f32, f32::max);
    (peak * 0.65 + avg * 0.35).clamp(0.0, 1.0)
}

fn smooth(prev: f32, target: f32) -> f32 {
    let alpha = if target > prev { 0.45 } else { 0.18 };
    prev + (target - prev) * alpha
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_low_bass_and_high_treble_sine_waves() {
        let sr = 48_000u32;

        // 100 Hz bass sine wave
        let mut bass_analyzer = SpectrumAnalyzer::new();
        let bass_wave: Vec<f32> = (0..FFT_SIZE)
            .map(|i| (TAU * 100.0 * (i as f32) / sr as f32).sin() * 0.8)
            .collect();
        let bass_spec = bass_analyzer.push_samples(&bass_wave, sr);
        assert!(bass_spec.bass > 0.15, "bass should be energetic: {bass_spec:?}");
        assert!(
            bass_spec.bass > bass_spec.treble * 2.0,
            "100 Hz sine must energize bass much more than treble: {bass_spec:?}"
        );

        // 8000 Hz treble sine wave
        let mut treble_analyzer = SpectrumAnalyzer::new();
        let treble_wave: Vec<f32> = (0..FFT_SIZE)
            .map(|i| (TAU * 8000.0 * (i as f32) / sr as f32).sin() * 0.8)
            .collect();
        let treble_spec = treble_analyzer.push_samples(&treble_wave, sr);
        assert!(treble_spec.treble > 0.15, "treble should be energetic: {treble_spec:?}");
        assert!(
            treble_spec.treble > treble_spec.bass * 2.0,
            "8 kHz sine must energize treble much more than bass: {treble_spec:?}"
        );
    }

    #[test]
    fn real_fft_matches_full_complex_fft_magnitudes() {
        let sr = 48_000u32;
        let signal: Vec<f32> = (0..FFT_SIZE)
            .map(|i| {
                let t = i as f32 / sr as f32;
                0.5 * (TAU * 187.5 * t).sin()
                    + 0.3 * (TAU * 1500.0 * t).cos()
                    + 0.25 * (TAU * 6000.0 * t).sin()
            })
            .collect();

        let mut analyzer = SpectrumAnalyzer::new();
        let _ = analyzer.push_samples(&signal, sr);

        // Reference full 512-point complex FFT on Hann-windowed signal
        let mut planner = FftPlanner::<f32>::new();
        let full_fft = planner.plan_fft_forward(FFT_SIZE);
        let mut ref_buf: Vec<Complex<f32>> = (0..FFT_SIZE)
            .map(|i| Complex::new(signal[i] * analyzer.window[i], 0.0))
            .collect();
        full_fft.process(&mut ref_buf);

        for k in 0..HALF_FFT {
            let ref_mag = ref_buf[k].norm();
            let got_mag = analyzer.mag_sq[k].sqrt();
            assert!(
                (ref_mag - got_mag).abs() < 1e-3,
                "bin {k} mismatch: ref={ref_mag}, got={got_mag}"
            );
        }
    }

    #[test]
    fn decays_gracefully_on_silence() {
        let mut analyzer = SpectrumAnalyzer::new();
        let wave: Vec<f32> = (0..FFT_SIZE)
            .map(|i| (TAU * 120.0 * (i as f32) / 48_000.0).sin() * 0.8)
            .collect();
        let active = analyzer.push_samples(&wave, 48_000);
        assert!(active.level > 0.2);

        for _ in 0..40 {
            analyzer.decay_silence();
        }
        assert!(analyzer.current().level < 0.01);
    }
}
