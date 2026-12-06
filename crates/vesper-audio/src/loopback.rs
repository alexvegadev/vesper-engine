use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use tracing::{debug, info, warn};
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
    IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE, eConsole, eRender,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};

use crate::fft::{AudioSpectrum, SpectrumAnalyzer};

const WAVE_FORMAT_PCM: u16 = 1;

/// Background WASAPI loopback capture engine feeding real-time FFT spectrum snapshots.
pub struct AudioLoopbackEngine {
    enabled: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    spectrum: Arc<RwLock<AudioSpectrum>>,
    thread: Option<JoinHandle<()>>,
}

impl AudioLoopbackEngine {
    pub fn start(initially_enabled: bool) -> Self {
        let enabled = Arc::new(AtomicBool::new(initially_enabled));
        let active = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let spectrum = Arc::new(RwLock::new(AudioSpectrum::default()));

        let t_enabled = enabled.clone();
        let t_active = active.clone();
        let t_stop = stop.clone();
        let t_spectrum = spectrum.clone();

        let thread = thread::Builder::new()
            .name("vesper-wasapi-loopback".into())
            .spawn(move || {
                run_loopback_thread(t_enabled, t_active, t_stop, t_spectrum);
            })
            .ok();

        Self {
            enabled,
            active,
            stop,
            spectrum,
            thread,
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> AudioSpectrum {
        if !self.enabled.load(Ordering::Acquire) {
            return AudioSpectrum::default();
        }
        self.spectrum
            .read()
            .map(|g| *g)
            .unwrap_or_default()
    }
}

impl Drop for AudioLoopbackEngine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn run_loopback_thread(
    enabled: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    spectrum: Arc<RwLock<AudioSpectrum>>,
) {
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if hr.is_err() && hr != RPC_E_CHANGED_MODE {
        warn!(hr = ?hr, "WASAPI loopback CoInitializeEx failed");
        return;
    }

    let mut analyzer = SpectrumAnalyzer::new();
    let mut mono_buf: Vec<f32> = Vec::with_capacity(2048);

    while !stop.load(Ordering::Acquire) {
        if !enabled.load(Ordering::Acquire) {
            active.store(false, Ordering::Release);
            analyzer.decay_silence();
            if let Ok(mut slot) = spectrum.write() {
                *slot = AudioSpectrum::default();
            }
            thread::sleep(Duration::from_millis(120));
            continue;
        }

        match capture_session(&enabled, &active, &stop, &spectrum, &mut analyzer, &mut mono_buf) {
            Ok(()) => {}
            Err(err) => {
                active.store(false, Ordering::Release);
                debug!(error = %err, "WASAPI loopback session interrupted; retrying shortly");
                thread::sleep(Duration::from_millis(1000));
            }
        }
    }

    active.store(false, Ordering::Release);
}

#[derive(Clone, Copy)]
enum SampleEncoding {
    Float32,
    Int16,
}

struct FormatInfo {
    sample_rate: u32,
    channels: usize,
    encoding: SampleEncoding,
}

fn capture_session(
    enabled: &AtomicBool,
    active: &AtomicBool,
    stop: &AtomicBool,
    spectrum: &RwLock<AudioSpectrum>,
    analyzer: &mut SpectrumAnalyzer,
    mono_buf: &mut Vec<f32>,
) -> Result<(), String> {
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| format!("CoCreateInstance(MMDeviceEnumerator): {e}"))?;

    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .map_err(|e| format!("GetDefaultAudioEndpoint: {e}"))?;

    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|e| format!("Activate(IAudioClient): {e}"))?;

    let mix_fmt_ptr = unsafe { client.GetMixFormat() }
        .map_err(|e| format!("GetMixFormat: {e}"))?;
    let format = unsafe { parse_wave_format(mix_fmt_ptr) };

    // 50 ms loopback buffer (500_000 in 100ns units)
    let init_res = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            500_000,
            0,
            mix_fmt_ptr,
            None,
        )
    };
    unsafe { CoTaskMemFree(Some(mix_fmt_ptr as *const _)) };
    init_res.map_err(|e| format!("IAudioClient::Initialize(LOOPBACK): {e}"))?;

    let format = format?;

    let capture: IAudioCaptureClient = unsafe { client.GetService() }
        .map_err(|e| format!("GetService(IAudioCaptureClient): {e}"))?;

    unsafe { client.Start() }.map_err(|e| format!("IAudioClient::Start: {e}"))?;
    active.store(true, Ordering::Release);
    info!(
        sample_rate = format.sample_rate,
        channels = format.channels,
        "WASAPI loopback FFT capture active"
    );

    while !stop.load(Ordering::Acquire) && enabled.load(Ordering::Acquire) {
        let mut had_audio = false;

        loop {
            let packet_len = unsafe { capture.GetNextPacketSize() }
                .map_err(|e| format!("GetNextPacketSize: {e}"))?;
            if packet_len == 0 {
                break;
            }

            let mut data_ptr: *mut u8 = std::ptr::null_mut();
            let mut frames: u32 = 0;
            let mut flags: u32 = 0;

            unsafe {
                capture
                    .GetBuffer(&mut data_ptr, &mut frames, &mut flags, None, None)
                    .map_err(|e| format!("GetBuffer: {e}"))?;
            }

            if frames > 0 && !data_ptr.is_null() {
                if (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 {
                    analyzer.decay_silence();
                } else {
                    mono_buf.clear();
                    unsafe {
                        decode_to_mono(data_ptr, frames as usize, &format, mono_buf);
                    }
                    analyzer.push_samples(mono_buf, format.sample_rate);
                    had_audio = true;
                }
            }

            unsafe {
                capture
                    .ReleaseBuffer(frames)
                    .map_err(|e| format!("ReleaseBuffer: {e}"))?;
            }
        }

        if !had_audio {
            analyzer.decay_silence();
        }

        if let Ok(mut slot) = spectrum.write() {
            *slot = analyzer.current();
        }

        thread::sleep(Duration::from_millis(16));
    }

    let _ = unsafe { client.Stop() };
    active.store(false, Ordering::Release);
    Ok(())
}

unsafe fn parse_wave_format(ptr: *const WAVEFORMATEX) -> Result<FormatInfo, String> {
    if ptr.is_null() {
        return Err("null WAVEFORMATEX".into());
    }
    let wf = unsafe { *ptr };
    let channels = wf.nChannels.max(1) as usize;
    let sample_rate = wf.nSamplesPerSec.max(8000);
    let tag = wf.wFormatTag;
    let bits = wf.wBitsPerSample;

    let encoding = if tag == WAVE_FORMAT_IEEE_FLOAT as u16 {
        SampleEncoding::Float32
    } else if tag == WAVE_FORMAT_PCM && bits == 16 {
        SampleEncoding::Int16
    } else if tag == WAVE_FORMAT_EXTENSIBLE as u16 {
        let ext = unsafe { *(ptr as *const WAVEFORMATEXTENSIBLE) };
        let sub = ext.SubFormat;
        if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
            SampleEncoding::Float32
        } else if sub == KSDATAFORMAT_SUBTYPE_PCM && bits == 16 {
            SampleEncoding::Int16
        } else {
            return Err(format!("unsupported extensible audio format (bits={bits})"));
        }
    } else {
        return Err(format!(
            "unsupported WASAPI mix format tag={tag} bits={bits}"
        ));
    };

    Ok(FormatInfo {
        sample_rate,
        channels,
        encoding,
    })
}

unsafe fn decode_to_mono(
    data_ptr: *const u8,
    frames: usize,
    format: &FormatInfo,
    out: &mut Vec<f32>,
) {
    let ch = format.channels;
    let inv_ch = 1.0 / ch as f32;

    match format.encoding {
        SampleEncoding::Float32 => {
            let slice = unsafe { std::slice::from_raw_parts(data_ptr as *const f32, frames * ch) };
            for frame in slice.chunks_exact(ch) {
                let sum: f32 = frame.iter().copied().sum();
                out.push((sum * inv_ch).clamp(-1.0, 1.0));
            }
        }
        SampleEncoding::Int16 => {
            let slice = unsafe { std::slice::from_raw_parts(data_ptr as *const i16, frames * ch) };
            for frame in slice.chunks_exact(ch) {
                let sum: f32 = frame.iter().map(|&s| s as f32 / 32768.0).sum();
                out.push((sum * inv_ch).clamp(-1.0, 1.0));
            }
        }
    }
}
