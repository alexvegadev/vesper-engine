use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, mpsc};

use serde::{Deserialize, Serialize};
use tracing::{debug, warn};
use vesper_protocol::{
    AudioPolicy, AudioStatus, BatteryPolicy, DaemonStatus, HostMode, MonitorId, MonitorInfo,
    PROTOCOL_VERSION, PaletteInfo, PauseReason, StartupStatus, TargetMonitor, ThemePolicy,
    TopologyKind, VideoFit, WallpaperAssignment, WallpaperSource, WatcherPolicy, WatcherStatus,
};
use vesper_render::{
    DEFAULT_SHADER_ID, builtin_shaders, find_builtin_shader, normalize_web_wallpaper_url,
};
use vesper_theme::{build_palette_info, palette_for_shader};
use vesper_watcher::WatcherDecision;

/// Persistent user configuration stored in `%APPDATA%\vesper-engine\config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistentConfig {
    #[serde(default = "default_fps")]
    pub target_fps: u32,
    #[serde(default = "default_shader_scale")]
    pub shader_render_scale: f32,
    #[serde(default = "default_volume")]
    pub volume: f32,
    #[serde(default = "default_true")]
    pub muted: bool,
    #[serde(default = "default_source")]
    pub default_source: WallpaperSource,
    #[serde(default)]
    pub monitor_sources: BTreeMap<String, WallpaperSource>,
    #[serde(default)]
    pub watcher_policy: WatcherPolicy,
    #[serde(default)]
    pub audio_policy: AudioPolicy,
    #[serde(default)]
    pub theme_policy: ThemePolicy,
}

fn default_fps() -> u32 {
    60
}

fn default_shader_scale() -> f32 {
    1.0
}

fn default_volume() -> f32 {
    0.5
}

fn default_true() -> bool {
    true
}

fn default_source() -> WallpaperSource {
    WallpaperSource::Shader {
        id: DEFAULT_SHADER_ID.to_string(),
    }
}

impl Default for PersistentConfig {
    fn default() -> Self {
        Self {
            target_fps: default_fps(),
            shader_render_scale: default_shader_scale(),
            volume: default_volume(),
            muted: true,
            default_source: default_source(),
            monitor_sources: BTreeMap::new(),
            watcher_policy: WatcherPolicy::default(),
            audio_policy: AudioPolicy::default(),
            theme_policy: ThemePolicy::default(),
        }
    }
}

impl PersistentConfig {
    pub fn config_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("vesper-engine").join("config.toml"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        if !path.exists() {
            return Self::default();
        }
        match fs::read_to_string(&path) {
            Ok(raw) => match toml::from_str::<Self>(&raw) {
                Ok(mut cfg) => {
                    cfg.target_fps = cfg.target_fps.clamp(1, 240);
                    cfg.shader_render_scale = cfg.shader_render_scale.clamp(0.25, 1.0);
                    cfg.volume = cfg.volume.clamp(0.0, 1.0);
                    if let WallpaperSource::Shader { id } = &cfg.default_source {
                        if find_builtin_shader(id).is_none() {
                            cfg.default_source = default_source();
                        }
                    }
                    debug!(path = %path.display(), "loaded persistent configuration");
                    cfg
                }
                Err(err) => {
                    warn!(path = %path.display(), error = %err, "failed to parse config; using defaults");
                    Self::default()
                }
            },
            Err(err) => {
                warn!(path = %path.display(), error = %err, "failed to read config; using defaults");
                Self::default()
            }
        }
    }

    /// Offload TOML persistence to a coalescing background writer thread with atomic rename so
    /// IPC config mutations never stall the daemon's main render loop on disk I/O.
    pub fn save(&self) {
        static CONFIG_SAVER: OnceLock<mpsc::Sender<PersistentConfig>> = OnceLock::new();
        let tx = CONFIG_SAVER.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<PersistentConfig>();
            let _ = std::thread::Builder::new()
                .name("vesper-config-saver".into())
                .spawn(move || {
                    while let Ok(mut latest) = rx.recv() {
                        // Coalesce rapid consecutive saves into a single atomic write.
                        while let Ok(newer) = rx.try_recv() {
                            latest = newer;
                        }
                        latest.write_to_disk_atomic();
                    }
                });
            tx
        });
        let _ = tx.send(self.clone());
    }

    fn write_to_disk_atomic(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match toml::to_string_pretty(self) {
            Ok(serialized) => {
                let tmp = path.with_extension("toml.tmp");
                if let Err(err) = fs::write(&tmp, &serialized) {
                    warn!(path = %tmp.display(), error = %err, "failed to write temp config");
                    return;
                }
                if fs::rename(&tmp, &path).is_err() {
                    if let Err(err) = fs::write(&path, serialized) {
                        warn!(path = %path.display(), error = %err, "failed to persist config");
                    }
                    let _ = fs::remove_file(&tmp);
                }
            }
            Err(err) => warn!(error = %err, "failed to serialize config"),
        }
    }
}

/// Authoritative runtime state owned by the daemon's main loop.
pub struct DaemonState {
    pub os_version: String,
    pub host_mode: HostMode,
    pub topology: TopologyKind,
    pub gpu_adapter: String,
    pub gpu_backend: String,
    pub target_fps: u32,
    pub effective_fps: u32,
    pub measured_fps: f32,
    pub frame_count: u64,
    pub volume: f32,
    pub muted: bool,
    pub palette: PaletteInfo,
    pub pause_reasons: BTreeSet<PauseReason>,
    pub monitors: Vec<MonitorInfo>,
    /// Precomputed `(min_x, min_y, inv_span_x, inv_span_y)` across all active monitors for O(1) cursor normalization.
    pub virtual_desktop_bounds: Option<(i32, i32, f32, f32)>,
    pub assignments: BTreeMap<MonitorId, WallpaperSource>,
    pub startup: StartupStatus,
    pub hotkey_label: String,
    pub config: PersistentConfig,
    pub persist_enabled: bool,
}

impl DaemonState {
    pub fn new(
        os_version: String,
        host_mode: HostMode,
        topology: TopologyKind,
        gpu_adapter: String,
        gpu_backend: String,
        monitors: Vec<MonitorInfo>,
        config: PersistentConfig,
        persist_enabled: bool,
    ) -> Self {
        let target_fps = config.target_fps.clamp(1, 240);
        let volume = config.volume.clamp(0.0, 1.0);
        let muted = config.muted;
        let mut state = Self {
            os_version,
            host_mode,
            topology,
            gpu_adapter,
            gpu_backend,
            target_fps,
            effective_fps: target_fps,
            measured_fps: 0.0,
            frame_count: 0,
            volume,
            muted,
            palette: build_palette_info(palette_for_shader(DEFAULT_SHADER_ID), false),
            pause_reasons: BTreeSet::new(),
            monitors: Vec::new(),
            virtual_desktop_bounds: None,
            assignments: BTreeMap::new(),
            startup: StartupStatus::default(),
            hotkey_label: String::new(),
            config,
            persist_enabled,
        };
        state.sync_monitors(monitors);
        state
    }

    /// Synchronize active monitor list while preserving existing per-monitor wallpaper assignments.
    pub fn sync_monitors(&mut self, monitors: Vec<MonitorInfo>) {
        self.monitors = monitors;
        self.virtual_desktop_bounds = compute_virtual_desktop_bounds(&self.monitors);
        let mut next_assignments = BTreeMap::new();
        for m in &self.monitors {
            let source = self
                .assignments
                .get(&m.id)
                .cloned()
                .or_else(|| self.config.monitor_sources.get(m.id.as_str()).cloned())
                .filter(is_source_valid)
                .unwrap_or_else(|| self.config.default_source.clone());
            next_assignments.insert(m.id.clone(), source);
        }
        self.assignments = next_assignments;
    }

    pub fn is_paused(&self) -> bool {
        !self.pause_reasons.is_empty()
    }

    /// Add an independent pause reason. Returns `true` if rendering transitioned to paused.
    pub fn add_pause_reason(&mut self, reason: PauseReason) -> bool {
        let was_paused = self.is_paused();
        self.pause_reasons.insert(reason);
        !was_paused && self.is_paused()
    }

    /// Remove an independent pause reason. Returns `true` if rendering transitioned to resumed
    /// (i.e. NO other pause reasons remain active).
    pub fn remove_pause_reason(&mut self, reason: PauseReason) -> bool {
        let was_paused = self.is_paused();
        self.pause_reasons.remove(&reason);
        was_paused && !self.is_paused()
    }

    /// Apply a [`WatcherDecision`] without touching `PauseReason::Manual`.
    ///
    /// Returns `Some(true)` if overall paused state became paused, `Some(false)` if resumed,
    /// or `None` if overall paused state did not change.
    pub fn apply_watcher_decision(&mut self, decision: &WatcherDecision) -> Option<bool> {
        let was_paused = self.is_paused();
        self.effective_fps = decision.effective_fps.clamp(1, self.target_fps);

        set_reason(&mut self.pause_reasons, PauseReason::FullscreenApp, decision.pause_fullscreen);
        set_reason(&mut self.pause_reasons, PauseReason::SessionLocked, decision.pause_session_lock);
        set_reason(&mut self.pause_reasons, PauseReason::BatterySaver, decision.pause_battery_saver);
        set_reason(&mut self.pause_reasons, PauseReason::DisplayOff, decision.pause_display_off);

        let is_now_paused = self.is_paused();
        if is_now_paused != was_paused {
            Some(is_now_paused)
        } else {
            None
        }
    }

    /// Resolve a `TargetMonitor` selector into concrete monitor IDs.
    pub fn resolve_targets(&self, target: &TargetMonitor) -> Result<Vec<MonitorId>, String> {
        match target {
            TargetMonitor::All => Ok(self.monitors.iter().map(|m| m.id.clone()).collect()),
            TargetMonitor::Primary => self
                .monitors
                .iter()
                .find(|m| m.is_primary)
                .or_else(|| self.monitors.first())
                .map(|m| vec![m.id.clone()])
                .ok_or_else(|| "no active monitors found".to_string()),
            TargetMonitor::Id(id) => {
                if self.monitors.iter().any(|m| &m.id == id) {
                    Ok(vec![id.clone()])
                } else {
                    Err(format!("monitor '{id}' not found"))
                }
            }
        }
    }

    /// Assign a shader to target monitor(s).
    pub fn apply_shader(
        &mut self,
        target: &TargetMonitor,
        shader_id: &str,
    ) -> Result<Vec<(MonitorId, WallpaperSource)>, String> {
        if find_builtin_shader(shader_id).is_none() {
            return Err(format!("unknown shader '{shader_id}'"));
        }
        let source = WallpaperSource::Shader {
            id: shader_id.to_string(),
        };
        self.apply_source(target, source)
    }

    /// Assign a local video file to target monitor(s).
    pub fn apply_video(
        &mut self,
        target: &TargetMonitor,
        path: &str,
        fit: VideoFit,
        muted: bool,
    ) -> Result<Vec<(MonitorId, WallpaperSource)>, String> {
        let p = Path::new(path);
        if !p.exists() {
            return Err(format!("video file does not exist: '{path}'"));
        }
        let canonical = fs::canonicalize(p)
            .map(|c| {
                let s = c.to_string_lossy().to_string();
                s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
            })
            .unwrap_or_else(|_| path.to_string());

        let source = WallpaperSource::Video {
            path: canonical,
            fit,
            muted,
        };
        self.apply_source(target, source)
    }

    /// Assign an interactive HTML/WebGL wallpaper via Edge WebView2.
    pub fn apply_web(
        &mut self,
        target: &TargetMonitor,
        raw_url: &str,
        muted: bool,
    ) -> Result<Vec<(MonitorId, WallpaperSource)>, String> {
        let normalized = normalize_web_wallpaper_url(raw_url).map_err(|e| e.to_string())?;
        let source = WallpaperSource::Web {
            url: normalized,
            muted,
        };
        self.apply_source(target, source)
    }

    /// Assign a local static image wallpaper (PNG, JPEG, WebP) rendered natively via `wgpu`.
    pub fn apply_image(
        &mut self,
        target: &TargetMonitor,
        path: &str,
        fit: VideoFit,
    ) -> Result<Vec<(MonitorId, WallpaperSource)>, String> {
        let p = Path::new(path);
        if !p.exists() {
            return Err(format!("image file does not exist: '{path}'"));
        }
        let canonical = fs::canonicalize(p)
            .map(|c| {
                let s = c.to_string_lossy().to_string();
                s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
            })
            .unwrap_or_else(|_| path.to_string());
        self.apply_source(
            target,
            WallpaperSource::Image {
                path: canonical,
                fit,
            },
        )
    }

    /// Load and validate a `project.json` wallpaper package directory and apply it.
    pub fn apply_package(
        &mut self,
        target: &TargetMonitor,
        package_dir: &str,
    ) -> Result<(String, Vec<(MonitorId, WallpaperSource)>), String> {
        let pkg = vesper_catalog::load_package_dir(Path::new(package_dir))
            .map_err(|e| e.to_string())?;
        let title = pkg.manifest.title.clone();
        let updates = self.apply_source(target, pkg.source)?;
        Ok((title, updates))
    }

    /// Compute the primary display's dominant accent RGB when a shader is active.
    pub fn primary_shader_accent(&self) -> Option<[u8; 3]> {
        let primary_id = self
            .monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| self.monitors.first())
            .map(|m| &m.id)?;
        match self.assignments.get(primary_id) {
            Some(WallpaperSource::Shader { id }) => Some(palette_for_shader(id)),
            Some(WallpaperSource::Web { .. }) => Some([72, 168, 255]),
            _ => None,
        }
    }

    fn apply_source(
        &mut self,
        target: &TargetMonitor,
        source: WallpaperSource,
    ) -> Result<Vec<(MonitorId, WallpaperSource)>, String> {
        let ids = self.resolve_targets(target)?;
        let mut updates = Vec::with_capacity(ids.len());
        for id in ids {
            self.assignments.insert(id.clone(), source.clone());
            self.config
                .monitor_sources
                .insert(id.as_str().to_string(), source.clone());
            updates.push((id, source.clone()));
        }
        if matches!(target, TargetMonitor::All) {
            self.config.default_source = source;
        }
        if self.persist_enabled {
            self.config.save();
        }
        Ok(updates)
    }

    /// Cycle target monitor(s) to the next built-in shader.
    pub fn next_shader(
        &mut self,
        target: &TargetMonitor,
    ) -> Result<Vec<(MonitorId, WallpaperSource)>, String> {
        let shaders = builtin_shaders();
        if shaders.is_empty() {
            return Err("no built-in shaders available".into());
        }
        let ids = self.resolve_targets(target)?;
        let mut updates = Vec::with_capacity(ids.len());
        for id in ids {
            let current_shader = match self.assignments.get(&id) {
                Some(WallpaperSource::Shader { id }) => id.as_str(),
                _ => "",
            };
            let idx = shaders
                .iter()
                .position(|s| s.id == current_shader)
                .map(|i| (i + 1) % shaders.len())
                .unwrap_or(0);
            let next_source = WallpaperSource::Shader {
                id: shaders[idx].id.to_string(),
            };
            self.assignments.insert(id.clone(), next_source.clone());
            self.config
                .monitor_sources
                .insert(id.as_str().to_string(), next_source.clone());
            updates.push((id, next_source));
        }
        if self.persist_enabled {
            self.config.save();
        }
        Ok(updates)
    }

    pub fn set_fps(&mut self, fps: u32) -> Result<u32, String> {
        if !(1..=240).contains(&fps) {
            return Err(format!("FPS must be between 1 and 240 (got {fps})"));
        }
        self.target_fps = fps;
        self.effective_fps = fps;
        self.config.target_fps = fps;
        if self.persist_enabled {
            self.config.save();
        }
        Ok(fps)
    }

    pub fn set_volume(&mut self, volume: f32) -> f32 {
        let clamped = volume.clamp(0.0, 1.0);
        self.volume = clamped;
        self.config.volume = clamped;
        if self.persist_enabled {
            self.config.save();
        }
        clamped
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        self.config.muted = muted;
        if self.persist_enabled {
            self.config.save();
        }
    }

    pub fn update_watcher_policy(
        &mut self,
        pause_on_fullscreen: Option<bool>,
        pause_on_quns_busy: Option<bool>,
        pause_on_session_lock: Option<bool>,
        battery_policy: Option<BatteryPolicy>,
    ) -> WatcherPolicy {
        if let Some(v) = pause_on_fullscreen {
            self.config.watcher_policy.pause_on_fullscreen = v;
        }
        if let Some(v) = pause_on_quns_busy {
            self.config.watcher_policy.pause_on_quns_busy = v;
        }
        if let Some(v) = pause_on_session_lock {
            self.config.watcher_policy.pause_on_session_lock = v;
        }
        if let Some(bp) = battery_policy {
            self.config.watcher_policy.battery_policy = bp;
        }
        if self.persist_enabled {
            self.config.save();
        }
        self.config.watcher_policy.clone()
    }

    pub fn update_audio_policy(
        &mut self,
        loopback_enabled: Option<bool>,
        auto_mute_on_external_audio: Option<bool>,
    ) -> AudioPolicy {
        if let Some(v) = loopback_enabled {
            self.config.audio_policy.loopback_enabled = v;
        }
        if let Some(v) = auto_mute_on_external_audio {
            self.config.audio_policy.auto_mute_on_external_audio = v;
        }
        if self.persist_enabled {
            self.config.save();
        }
        self.config.audio_policy.clone()
    }

    pub fn set_auto_theme_dwm(&mut self, enabled: bool) -> ThemePolicy {
        self.config.theme_policy.auto_theme_dwm = enabled;
        if self.persist_enabled {
            self.config.save();
        }
        self.config.theme_policy.clone()
    }

    pub fn snapshot(
        &self,
        backend_name: &str,
        watcher: WatcherStatus,
        audio: AudioStatus,
    ) -> DaemonStatus {
        let assignments = self
            .monitors
            .iter()
            .map(|m| WallpaperAssignment {
                monitor_id: m.id.clone(),
                source: self
                    .assignments
                    .get(&m.id)
                    .cloned()
                    .unwrap_or_else(default_source),
                backend: backend_name.to_string(),
            })
            .collect();

        DaemonStatus {
            protocol_version: PROTOCOL_VERSION,
            os_version: self.os_version.clone(),
            host_mode: self.host_mode,
            topology: self.topology,
            target_fps: self.target_fps,
            measured_fps: self.measured_fps,
            frame_count: self.frame_count,
            gpu_adapter: self.gpu_adapter.clone(),
            gpu_backend: self.gpu_backend.clone(),
            volume: self.volume,
            muted: self.muted,
            paused: self.is_paused(),
            pause_reasons: self.pause_reasons.clone(),
            watcher,
            audio,
            palette: self.palette.clone(),
            theme_policy: self.config.theme_policy.clone(),
            startup: self.startup.clone(),
            hotkey_label: self.hotkey_label.clone(),
            monitors: self.monitors.clone(),
            assignments,
        }
    }
}

fn compute_virtual_desktop_bounds(monitors: &[MonitorInfo]) -> Option<(i32, i32, f32, f32)> {
    let first = monitors.first()?;
    let mut min_x = first.bounds.x;
    let mut min_y = first.bounds.y;
    let mut max_x = first.bounds.x + first.bounds.width as i32;
    let mut max_y = first.bounds.y + first.bounds.height as i32;
    for m in &monitors[1..] {
        min_x = min_x.min(m.bounds.x);
        min_y = min_y.min(m.bounds.y);
        max_x = max_x.max(m.bounds.x + m.bounds.width as i32);
        max_y = max_y.max(m.bounds.y + m.bounds.height as i32);
    }
    let inv_span_x = 1.0 / (max_x - min_x).max(1) as f32;
    let inv_span_y = 1.0 / (max_y - min_y).max(1) as f32;
    Some((min_x, min_y, inv_span_x, inv_span_y))
}

fn set_reason(set: &mut BTreeSet<PauseReason>, reason: PauseReason, active: bool) {
    if active {
        set.insert(reason);
    } else {
        set.remove(&reason);
    }
}

fn is_source_valid(src: &WallpaperSource) -> bool {
    match src {
        WallpaperSource::Shader { id } => find_builtin_shader(id).is_some(),
        WallpaperSource::Video { path, .. } => Path::new(path).exists(),
        WallpaperSource::Web { url, .. } => normalize_web_wallpaper_url(url).is_ok(),
        WallpaperSource::Image { path, .. } => Path::new(path).exists(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vesper_protocol::Rect;

    fn sample_monitors() -> Vec<MonitorInfo> {
        vec![
            MonitorInfo {
                id: MonitorId::new(r"\\.\DISPLAY1"),
                device_name: r"\\.\DISPLAY1".into(),
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: 1920,
                    height: 1080,
                },
                work_area: Rect {
                    x: 0,
                    y: 0,
                    width: 1920,
                    height: 1040,
                },
                dpi_x: 96,
                dpi_y: 96,
                scale_percent: 100,
                is_primary: true,
            },
            MonitorInfo {
                id: MonitorId::new(r"\\.\DISPLAY2"),
                device_name: r"\\.\DISPLAY2".into(),
                bounds: Rect {
                    x: 1920,
                    y: 0,
                    width: 2560,
                    height: 1440,
                },
                work_area: Rect {
                    x: 1920,
                    y: 0,
                    width: 2560,
                    height: 1400,
                },
                dpi_x: 120,
                dpi_y: 120,
                scale_percent: 125,
                is_primary: false,
            },
        ]
    }

    #[test]
    fn independent_pause_reasons_do_not_clobber_each_other() {
        let mut state = DaemonState::new(
            "Windows 11".into(),
            HostMode::Desktop,
            TopologyKind::Win11RaisedProgman,
            "Test GPU".into(),
            "Dx12".into(),
            sample_monitors(),
            PersistentConfig::default(),
            false,
        );

        assert!(!state.is_paused());
        assert!(state.add_pause_reason(PauseReason::Manual));
        assert!(state.is_paused());

        // Watcher triggers FullscreenApp while Manual is already active
        let fs_on = WatcherDecision {
            pause_fullscreen: true,
            pause_session_lock: false,
            pause_battery_saver: false,
            pause_display_off: false,
            effective_fps: 60,
        };
        assert_eq!(state.apply_watcher_decision(&fs_on), None);
        assert_eq!(state.pause_reasons.len(), 2);

        // Fullscreen app exits — Manual pause MUST remain active!
        let fs_off = WatcherDecision {
            pause_fullscreen: false,
            pause_session_lock: false,
            pause_battery_saver: false,
            pause_display_off: false,
            effective_fps: 60,
        };
        assert_eq!(state.apply_watcher_decision(&fs_off), None);
        assert!(state.is_paused());
        assert!(state.pause_reasons.contains(&PauseReason::Manual));

        // Removing Manual now transitions back to resumed.
        assert!(state.remove_pause_reason(PauseReason::Manual));
        assert!(!state.is_paused());
    }

    #[test]
    fn per_monitor_shader_assignment_and_next() {
        let mut state = DaemonState::new(
            "Windows 11".into(),
            HostMode::Desktop,
            TopologyKind::Win11RaisedProgman,
            "Test GPU".into(),
            "Dx12".into(),
            sample_monitors(),
            PersistentConfig::default(),
            false,
        );

        let disp2 = MonitorId::new(r"\\.\DISPLAY2");
        state
            .apply_shader(&TargetMonitor::Id(disp2.clone()), "vesper-dusk")
            .expect("apply shader to display 2");

        assert_eq!(
            state.assignments.get(&MonitorId::new(r"\\.\DISPLAY1")),
            Some(&WallpaperSource::Shader {
                id: "vesper-aurora".into()
            })
        );
        assert_eq!(
            state.assignments.get(&disp2),
            Some(&WallpaperSource::Shader {
                id: "vesper-dusk".into()
            })
        );

        let updates = state
            .next_shader(&TargetMonitor::Id(disp2.clone()))
            .expect("cycle display 2 to spectrum");
        assert_eq!(
            updates[0].1,
            WallpaperSource::Shader {
                id: "vesper-spectrum".into()
            }
        );

        let wrapped = state
            .next_shader(&TargetMonitor::Id(disp2.clone()))
            .expect("wrap display 2 back to aurora");
        assert_eq!(
            wrapped[0].1,
            WallpaperSource::Shader {
                id: "vesper-aurora".into()
            }
        );
    }
}
