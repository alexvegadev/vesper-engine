//! WASAPI real-time audio loopback capture (`rustfft`) and external audio session
//! auto-muting (`IAudioSessionManager2`) for Vesper Engine.

pub mod fft;
pub mod loopback;
pub mod sessions;

pub use fft::{AudioSpectrum, FFT_SIZE, SPECTRUM_BANDS, SpectrumAnalyzer};
pub use loopback::AudioLoopbackEngine;
pub use sessions::{
    AutoMuteTracker, ExternalAudioMonitor, ExternalAudioState, detect_external_audible_session,
};
