use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use tracing::{debug, info, warn};
use windows::Win32::Foundation::{CloseHandle, HANDLE, RPC_E_CHANGED_MODE};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eConsole, eRender,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};

use crate::fft::{AudioSpectrum, SPECTRUM_BANDS, SpectrumAnalyzer};

const WAVE_FORMAT_PCM: u16 = 1;

/// Wait-free, lock-free atomic snapshot storage for [`AudioSpectrum`] (20 `f32` lanes).
struct AtomicSpectrum {
    slots: [AtomicU32; 4 + SPECTRUM_BANDS],
}

impl Default for AtomicSpectrum {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| AtomicU32::new(0)),
        }
    }
}

impl AtomicSpectrum {
    fn store(&self, s: &AudioSpectrum) {
        self.slots[0].store(s.level.to_bits(), Ordering::Relaxed);
        self.slots[1].store(s.bass.to_bits(), Ordering::Relaxed);
        self.slots[2].store(s.mid.to_bits(), Ordering::Relaxed);
        self.slots[3].store(s.treble.to_bits(), Ordering::Relaxed);
        for (i, &b) in s.bands.iter().enumerate() {
            self.slots[4 + i].store(b.to_bits(), Ordering::Relaxed);
        }
        std::sync::atomic::fence(Ordering::Release);
    }

    fn clear(&self) {
        for slot in &self.slots {
            slot.store(0, Ordering::Relaxed);
        }
        std::sync::atomic::fence(Ordering::Release);
    }

    fn load(&self) -> AudioSpectrum {
        std::sync::atomic::fence(Ordering::Acquire);
        let mut bands = [0.0_f32; SPECTRUM_BANDS];
        for (i, b) in bands.iter_mut().enumerate() {
            *b = f32::from_bits(self.slots[4 + i].load(Ordering::Relaxed));
        }
        AudioSpectrum {
            level: f32::from_bits(self.slots[0].load(Ordering::Relaxed)),
            bass: f32::from_bits(self.slots[1].load(Ordering::Relaxed)),
            mid: f32::from_bits(self.slots[2].load(Ordering::Relaxed)),
            treble: f32::from_bits(self.slots[3].load(Ordering::Relaxed)),
            bands,
        }
    }
}

struct LoopbackControl {
    enabled: bool,
    suspended: bool,
    stop: bool,
}

impl LoopbackControl {
    fn should_capture(&self) -> bool {
        self.enabled && !self.suspended && !self.stop
    }
}

struct SharedState {
    control: Mutex<LoopbackControl>,
    cvar: Condvar,
    should_capture_fast: AtomicBool,
    active: AtomicBool,
    spectrum: AtomicSpectrum,
    wake_event_raw: usize,
}

impl SharedState {
    fn signal_wake(&self) {
        if self.wake_event_raw != 0 {
            let _ = unsafe { SetEvent(HANDLE(self.wake_event_raw as *mut _)) };
        }
    }
}

/// Event-driven background WASAPI loopback capture engine feeding wait-free FFT spectrum snapshots.
///
/// Parks cleanly on a `Condvar` (0 Hz CPU wakeups) whenever disabled, suspended (daemon paused
/// or no shader surface active), and uses WASAPI `EVENTCALLBACK` when supported.
pub struct AudioLoopbackEngine {
    shared: Arc<SharedState>,
    thread: Option<JoinHandle<()>>,
}

impl AudioLoopbackEngine {
    pub fn start(initially_enabled: bool) -> Self {
        let wake_event_raw = unsafe { CreateEventW(None, false, false, None) }
            .map(|h| h.0 as usize)
            .unwrap_or(0);

        let shared = Arc::new(SharedState {
            control: Mutex::new(LoopbackControl {
                enabled: initially_enabled,
                suspended: false,
                stop: false,
            }),
            cvar: Condvar::new(),
            should_capture_fast: AtomicBool::new(initially_enabled),
            active: AtomicBool::new(false),
            spectrum: AtomicSpectrum::default(),
            wake_event_raw,
        });

        let t_shared = shared.clone();
        let thread = thread::Builder::new()
            .name("vesper-wasapi-loopback".into())
            .spawn(move || {
                run_loopback_thread(t_shared);
            })
            .ok();

        Self { shared, thread }
    }

    pub fn set_enabled(&self, enabled: bool) {
        let mut guard = self.shared.control.lock().unwrap_or_else(|e| e.into_inner());
        if guard.enabled == enabled {
            return;
        }
        guard.enabled = enabled;
        let active_want = guard.should_capture();
        self.shared
            .should_capture_fast
            .store(active_want, Ordering::Release);
        drop(guard);
        self.shared.cvar.notify_one();
        self.shared.signal_wake();
    }

    /// Temporarily suspend loopback capture (e.g. while daemon is paused or no WGSL shader is
    /// visible) without modifying the user's `enabled` preference.
    pub fn set_suspended(&self, suspended: bool) {
        let mut guard = self.shared.control.lock().unwrap_or_else(|e| e.into_inner());
        if guard.suspended == suspended {
            return;
        }
        guard.suspended = suspended;
        let active_want = guard.should_capture();
        self.shared
            .should_capture_fast
            .store(active_want, Ordering::Release);
        drop(guard);
        self.shared.cvar.notify_one();
        self.shared.signal_wake();
    }

    pub fn is_active(&self) -> bool {
        self.shared.active.load(Ordering::Acquire)
    }

    /// Wait-free snapshot of the current smoothed FFT spectrum.
    pub fn snapshot(&self) -> AudioSpectrum {
        if !self.shared.should_capture_fast.load(Ordering::Acquire) {
            return AudioSpectrum::default();
        }
        self.shared.spectrum.load()
    }
}

impl Drop for AudioLoopbackEngine {
    fn drop(&mut self) {
        {
            let mut guard = self.shared.control.lock().unwrap_or_else(|e| e.into_inner());
            guard.stop = true;
            self.shared
                .should_capture_fast
                .store(false, Ordering::Release);
        }
        self.shared.cvar.notify_one();
        self.shared.signal_wake();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        if self.shared.wake_event_raw != 0 {
            let _ = unsafe { CloseHandle(HANDLE(self.shared.wake_event_raw as *mut _)) };
        }
    }
}

fn run_loopback_thread(shared: Arc<SharedState>) {
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if hr.is_err() && hr != RPC_E_CHANGED_MODE {
        warn!(hr = ?hr, "WASAPI loopback CoInitializeEx failed");
        return;
    }

    let mut analyzer = SpectrumAnalyzer::new();
    let mut mono_buf: Vec<f32> = Vec::with_capacity(2048);

    loop {
        // Park with 0 Hz CPU wakeups whenever disabled or suspended.
        {
            let mut guard = shared.control.lock().unwrap_or_else(|e| e.into_inner());
            while !guard.stop && !guard.should_capture() {
                shared.active.store(false, Ordering::Release);
                analyzer.reset();
                shared.spectrum.clear();
                guard = shared.cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
            }
            if guard.stop {
                break;
            }
        }

        match capture_session(&shared, &mut analyzer, &mut mono_buf) {
            Ok(()) => {}
            Err(err) => {
                shared.active.store(false, Ordering::Release);
                debug!(error = %err, "WASAPI loopback session interrupted; retrying shortly");
                // Interruptible retry wait so shutdown/suspend is instantaneous.
                if shared.wake_event_raw != 0 {
                    unsafe {
                        let _ = WaitForSingleObject(HANDLE(shared.wake_event_raw as *mut _), 1000);
                    }
                } else {
                    thread::sleep(std::time::Duration::from_millis(1000));
                }
            }
        }
    }

    shared.active.store(false, Ordering::Release);
    shared.spectrum.clear();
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

struct OwnedEvent(HANDLE);

impl Drop for OwnedEvent {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn capture_session(
    shared: &SharedState,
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

    // Prefer event-driven WASAPI loopback (0 Hz wakeups during desktop silence), falling back
    // to timed wake waits if a driver rejects EVENTCALLBACK on loopback streams.
    let audio_event = unsafe { CreateEventW(None, false, false, None) }.ok().map(OwnedEvent);
    let mut event_driven = false;

    let init_res = if let Some(ref ev) = audio_event {
        let ev_res = unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                500_000,
                0,
                mix_fmt_ptr,
                None,
            )
        };
        if ev_res.is_ok() && unsafe { client.SetEventHandle(ev.0) }.is_ok() {
            event_driven = true;
            Ok(())
        } else {
            // Re-activate client cleanly if event-driven init failed on this audio driver.
            let fallback_client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
                .map_err(|e| format!("Activate(IAudioClient fallback): {e}"))?;
            let r = unsafe {
                fallback_client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK,
                    500_000,
                    0,
                    mix_fmt_ptr,
                    None,
                )
            };
            unsafe { CoTaskMemFree(Some(mix_fmt_ptr as *const _)) };
            r.map_err(|e| format!("IAudioClient::Initialize(LOOPBACK): {e}"))?;
            return run_capture_loop(shared, analyzer, mono_buf, fallback_client, format?, None);
        }
    } else {
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                500_000,
                0,
                mix_fmt_ptr,
                None,
            )
        }
    };
    unsafe { CoTaskMemFree(Some(mix_fmt_ptr as *const _)) };
    init_res.map_err(|e| format!("IAudioClient::Initialize(LOOPBACK): {e}"))?;

    let format = format?;
    let ev_opt = if event_driven { audio_event } else { None };
    run_capture_loop(shared, analyzer, mono_buf, client, format, ev_opt)
}

fn run_capture_loop(
    shared: &SharedState,
    analyzer: &mut SpectrumAnalyzer,
    mono_buf: &mut Vec<f32>,
    client: IAudioClient,
    format: FormatInfo,
    audio_event: Option<OwnedEvent>,
) -> Result<(), String> {
    let capture: IAudioCaptureClient = unsafe { client.GetService() }
        .map_err(|e| format!("GetService(IAudioCaptureClient): {e}"))?;

    unsafe { client.Start() }.map_err(|e| format!("IAudioClient::Start: {e}"))?;
    shared.active.store(true, Ordering::Release);
    info!(
        sample_rate = format.sample_rate,
        channels = format.channels,
        event_driven = audio_event.is_some(),
        "WASAPI loopback FFT capture active"
    );

    let wake_handle = HANDLE(shared.wake_event_raw as *mut _);

    while shared.should_capture_fast.load(Ordering::Acquire) {
        mono_buf.clear();
        let mut had_audio = false;

        // Drain ALL queued WASAPI packets first so we run at most ONE FFT per wake.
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

            if frames > 0
                && !data_ptr.is_null()
                && (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) == 0
            {
                unsafe {
                    decode_to_mono(data_ptr, frames as usize, &format, mono_buf);
                }
                had_audio = true;
            }

            unsafe {
                capture
                    .ReleaseBuffer(frames)
                    .map_err(|e| format!("ReleaseBuffer: {e}"))?;
            }
        }

        if had_audio && !mono_buf.is_empty() {
            analyzer.push_samples(mono_buf, format.sample_rate);
        } else {
            analyzer.decay_silence();
        }

        let current = analyzer.current();
        shared.spectrum.store(&current);

        if let Some(ref audio_ev) = audio_event {
            // While decaying toward silence keep a 20 ms tick; once quiet, block INFINITE
            // until either audio starts playing or control wakes us (0 Hz idle wakeups).
            let timeout_ms = if current.level > 0.002 { 20 } else { INFINITE };
            if shared.wake_event_raw != 0 {
                let handles = [wake_handle, audio_ev.0];
                unsafe {
                    let _ = WaitForMultipleObjects(&handles, false, timeout_ms);
                }
            } else {
                unsafe {
                    let _ = WaitForSingleObject(audio_ev.0, timeout_ms);
                }
            }
        } else if shared.wake_event_raw != 0 {
            unsafe {
                let _ = WaitForSingleObject(wake_handle, 16);
            }
        } else {
            thread::sleep(std::time::Duration::from_millis(16));
        }
    }

    let _ = unsafe { client.Stop() };
    shared.active.store(false, Ordering::Release);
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
    out.reserve(frames);

    match format.encoding {
        SampleEncoding::Float32 => {
            let slice = unsafe { std::slice::from_raw_parts(data_ptr as *const f32, frames * ch) };
            match ch {
                1 => {
                    for &s in slice {
                        out.push(s.clamp(-1.0, 1.0));
                    }
                }
                2 => {
                    // Specialized stereo fast path for SIMD auto-vectorization.
                    for pair in slice.chunks_exact(2) {
                        out.push(((pair[0] + pair[1]) * 0.5).clamp(-1.0, 1.0));
                    }
                }
                _ => {
                    let inv_ch = 1.0 / ch as f32;
                    for frame in slice.chunks_exact(ch) {
                        let sum: f32 = frame.iter().copied().sum();
                        out.push((sum * inv_ch).clamp(-1.0, 1.0));
                    }
                }
            }
        }
        SampleEncoding::Int16 => {
            let slice = unsafe { std::slice::from_raw_parts(data_ptr as *const i16, frames * ch) };
            const INV_I16: f32 = 1.0 / 32768.0;
            match ch {
                1 => {
                    for &s in slice {
                        out.push((s as f32 * INV_I16).clamp(-1.0, 1.0));
                    }
                }
                2 => {
                    const HALF_INV_I16: f32 = 0.5 / 32768.0;
                    for pair in slice.chunks_exact(2) {
                        out.push(((pair[0] as f32 + pair[1] as f32) * HALF_INV_I16).clamp(-1.0, 1.0));
                    }
                }
                _ => {
                    let inv_ch = INV_I16 / ch as f32;
                    for frame in slice.chunks_exact(ch) {
                        let sum: f32 = frame.iter().map(|&s| s as f32).sum();
                        out.push((sum * inv_ch).clamp(-1.0, 1.0));
                    }
                }
            }
        }
    }
}
