use std::f32::consts::TAU;
use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

/// FFT window size in mono samples (~10.7 ms at 48 kHz — low latency & crisp bass resolution).
pub const FFT_SIZE: usize = 512;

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

/// Real-time Hann-windowed `rustfft` spectrum analyzer with exponential attack/release smoothing.
pub struct SpectrumAnalyzer {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    ring: Vec<f32>,
    write_pos: usize,
    scratch: Vec<Complex<f32>>,
    buffer: Vec<Complex<f32>>,
    current: AudioSpectrum,
}

impl SpectrumAnalyzer {
    pub fn new() -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let scratch_len = fft.get_inplace_scratch_len();

        let window: Vec<f32> = (0..FFT_SIZE)
            .map(|i| 0.5 * (1.0 - (TAU * i as f32 / (FFT_SIZE - 1) as f32).cos()))
            .collect();

        Self {
            fft,
            window,
            ring: vec![0.0; FFT_SIZE],
            write_pos: 0,
            scratch: vec![Complex::new(0.0, 0.0); scratch_len],
            buffer: vec![Complex::new(0.0, 0.0); FFT_SIZE],
            current: AudioSpectrum::default(),
        }
    }

    pub fn current(&self) -> AudioSpectrum {
        self.current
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
    }

    /// Push mono audio samples (`-1.0..=1.0`) and recompute the smoothed FFT spectrum.
    pub fn push_samples(&mut self, samples: &[f32], sample_rate_hz: u32) -> AudioSpectrum {
        if samples.is_empty() {
            self.decay_silence();
            return self.current;
        }

        for &s in samples {
            self.ring[self.write_pos] = s;
            self.write_pos = (self.write_pos + 1) % FFT_SIZE;
        }

        // Copy ring buffer in chronological order with Hann window applied.
        let mut rms_acc = 0.0_f32;
        for i in 0..FFT_SIZE {
            let sample = self.ring[(self.write_pos + i) % FFT_SIZE];
            rms_acc += sample * sample;
            self.buffer[i] = Complex::new(sample * self.window[i], 0.0);
        }

        self.fft
            .process_with_scratch(&mut self.buffer, &mut self.scratch);

        let nyquist_bins = FFT_SIZE / 2;
        let hz_per_bin = (sample_rate_hz.max(8000) as f32) / (FFT_SIZE as f32);
        let norm_scale = 2.0 / (FFT_SIZE as f32);

        // Compute logarithmic band edges from 35 Hz to 14,000 Hz.
        let min_hz = 35.0_f32;
        let max_hz = (sample_rate_hz as f32 * 0.45).min(14_000.0).max(1_000.0);
        let log_ratio = (max_hz / min_hz).ln();

        let mut target_bands = [0.0_f32; SPECTRUM_BANDS];
        for (band_idx, slot) in target_bands.iter_mut().enumerate() {
            let f0 = min_hz * (log_ratio * (band_idx as f32 / SPECTRUM_BANDS as f32)).exp();
            let f1 =
                min_hz * (log_ratio * ((band_idx + 1) as f32 / SPECTRUM_BANDS as f32)).exp();

            let b0 = ((f0 / hz_per_bin).floor() as usize).clamp(1, nyquist_bins - 1);
            let b1 = ((f1 / hz_per_bin).ceil() as usize).clamp(b0 + 1, nyquist_bins);

            let mut peak = 0.0_f32;
            for bin in &self.buffer[b0..b1] {
                let mag = bin.norm() * norm_scale;
                if mag > peak {
                    peak = mag;
                }
            }
            // Perceptual log compression to [0.0, 1.0] with gentle high-frequency lift.
            let boost = 1.0 + (band_idx as f32 / SPECTRUM_BANDS as f32) * 1.4;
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
