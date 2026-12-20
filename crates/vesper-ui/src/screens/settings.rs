use std::fmt;

use iced::widget::{
    Space, button, column, container, pick_list, progress_bar, row, scrollable, slider, text,
    toggler,
};
use iced::{Alignment, Color, Element, Length, Padding};
use vesper_catalog::{InstallMode, UpdateCheckResult};
use vesper_protocol::{BatteryPolicy, DaemonStatus, StartupStatus, VideoFit};

use crate::app::Message;
use crate::style::{self, AppThemeChoice};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryPolicyOption {
    Pause,
    Throttle30,
    Throttle24,
    Ignore,
}

impl BatteryPolicyOption {
    pub const ALL: &'static [Self] = &[
        Self::Pause,
        Self::Throttle30,
        Self::Throttle24,
        Self::Ignore,
    ];

    pub fn from_policy(policy: BatteryPolicy) -> Self {
        match policy {
            BatteryPolicy::Pause => Self::Pause,
            BatteryPolicy::ThrottleFps(fps) if fps <= 24 => Self::Throttle24,
            BatteryPolicy::ThrottleFps(_) => Self::Throttle30,
            BatteryPolicy::Ignore => Self::Ignore,
        }
    }

    pub fn to_policy(self) -> BatteryPolicy {
        match self {
            Self::Pause => BatteryPolicy::Pause,
            Self::Throttle30 => BatteryPolicy::ThrottleFps(30),
            Self::Throttle24 => BatteryPolicy::ThrottleFps(24),
            Self::Ignore => BatteryPolicy::Ignore,
        }
    }
}

impl fmt::Display for BatteryPolicyOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pause => f.write_str("Pause immediately on battery"),
            Self::Throttle30 => f.write_str("Throttle to 30 FPS (pause in Battery Saver)"),
            Self::Throttle24 => f.write_str("Throttle to 24 FPS (pause in Battery Saver)"),
            Self::Ignore => f.write_str("Ignore battery state"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoFitOption {
    Cover,
    Contain,
    Stretch,
}

impl VideoFitOption {
    pub const ALL: &'static [Self] = &[Self::Cover, Self::Contain, Self::Stretch];

    pub fn from_fit(fit: VideoFit) -> Self {
        match fit {
            VideoFit::Cover => Self::Cover,
            VideoFit::Contain => Self::Contain,
            VideoFit::Stretch => Self::Stretch,
        }
    }

    pub fn to_fit(self) -> VideoFit {
        match self {
            Self::Cover => VideoFit::Cover,
            Self::Contain => VideoFit::Contain,
            Self::Stretch => VideoFit::Stretch,
        }
    }
}

impl fmt::Display for VideoFitOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cover => f.write_str("Cover (Fill & Crop)"),
            Self::Contain => f.write_str("Contain (Letterbox)"),
            Self::Stretch => f.write_str("Stretch"),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn view<'a>(
    status: Option<&'a DaemonStatus>,
    startup: &'a StartupStatus,
    pipe_name: &'a str,
    hotkey_label: &'a str,
    theme_choice: AppThemeChoice,
    video_fit: VideoFit,
    fps_slider: u32,
    volume_slider: u8,
    install_mode: InstallMode,
    update_status: &'a str,
    available_update: Option<&'a UpdateCheckResult>,
    update_checking: bool,
    update_installing: bool,
) -> Element<'a, Message> {
    let policy = status
        .map(|s| s.watcher.policy.clone())
        .unwrap_or_default();
    let muted = status.map(|s| s.muted).unwrap_or(true);
    let measured_fps = status.map(|s| s.measured_fps).unwrap_or(0.0);
    let target_fps = status.map(|s| s.target_fps).unwrap_or(fps_slider).max(1);
    let fps_ratio = (measured_fps / target_fps as f32).clamp(0.0, 1.0) * 100.0;

    let hero = column![
        text("Settings").size(22).font(style::font_bold()),
        text("Performance, Win32 Watcher automation, WASAPI audio reactivity, and appearance")
            .size(12)
            .style(style::muted_text),
    ]
    .spacing(2);

    // 1. Performance & Playback Card
    let perf_card = container(
        column![
            row![
                text("Performance & Video Playback")
                    .size(15)
                    .font(style::font_semibold()),
                Space::with_width(Length::Fill),
                container(
                    text(format!("{measured_fps:.1} / {target_fps} FPS"))
                        .size(11)
                        .font(style::font_semibold())
                        .style(style::primary_text)
                )
                .padding(Padding::from([3, 10]))
                .style(style::pill(Color::from_rgb(0.16, 0.88, 0.70))),
            ]
            .align_y(Alignment::Center),
            progress_bar(0.0..=100.0, fps_ratio)
                .height(Length::Fixed(5.0))
                .style(style::clean_progress_bar),
            Space::with_height(4),
            row![
                text(format!("Target Frame Rate: {fps_slider} FPS"))
                    .size(13)
                    .font(style::font_medium())
                    .width(Length::Fixed(220.0)),
                slider(15..=120, fps_slider, Message::FpsSliding)
                    .on_release(Message::FpsCommit)
                    .style(style::clean_slider),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            row![
                text(format!("Video Volume: {volume_slider}%"))
                    .size(13)
                    .font(style::font_medium())
                    .width(Length::Fixed(220.0)),
                slider(0..=100, volume_slider, Message::VolumeSliding)
                    .on_release(Message::VolumeCommit)
                    .style(style::clean_slider),
                toggler(!muted)
                    .label(if muted { "Muted" } else { "Audio On" })
                    .on_toggle(|_| Message::ToggleMute)
                    .style(style::clean_toggler)
                    .size(18),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            row![
                text("Video Scaling Mode")
                    .size(13)
                    .font(style::font_medium())
                    .width(Length::Fixed(220.0)),
                pick_list(
                    VideoFitOption::ALL,
                    Some(VideoFitOption::from_fit(video_fit)),
                    |opt| Message::SetVideoFit(opt.to_fit()),
                )
                .style(style::clean_pick_list)
                .width(Length::Fixed(260.0)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ]
        .spacing(13),
    )
    .padding(20)
    .width(Length::Fill)
    .style(style::card(false));

    // 2. Win32 Resource Watcher Card
    let watcher_summary = if let Some(s) = status {
        let power = match (s.watcher.ac_power, s.watcher.battery_percent) {
            (Some(true), Some(p)) => format!("AC Power ({p}%)"),
            (Some(true), None) => "AC Power (Desktop)".into(),
            (Some(false), Some(p)) => format!("On Battery ({p}%)"),
            (Some(false), None) => "On Battery".into(),
            _ => "Power Unknown".into(),
        };
        let fs = s
            .watcher
            .fullscreen_source
            .as_deref()
            .unwrap_or("none");
        format!(
            "Live signals: {power} | Fullscreen: {fs} | Locked: {}",
            s.watcher.session_locked
        )
    } else {
        "Watcher telemetry available when vesper-daemon is running.".into()
    };

    let watcher_card = container(
        column![
            text("Win32 Resource Watcher")
                .size(15)
                .font(style::font_semibold()),
            text(watcher_summary).size(12).style(style::muted_text),
            Space::with_height(2),
            toggler(policy.pause_on_fullscreen)
                .label("Auto-pause immediately when a fullscreen or borderless game is active")
                .on_toggle(Message::TogglePauseOnFullscreen)
                .style(style::clean_toggler)
                .size(18),
            toggler(policy.pause_on_quns_busy)
                .label("Also pause during Windows QUNS_BUSY (presentation settings)")
                .on_toggle(Message::TogglePauseOnQunsBusy)
                .style(style::clean_toggler)
                .size(18),
            toggler(policy.pause_on_session_lock)
                .label("Suspend rendering & hardware decoding when Windows locks (Win+L)")
                .on_toggle(Message::TogglePauseOnSessionLock)
                .style(style::clean_toggler)
                .size(18),
            row![
                text("Battery Behavior")
                    .size(13)
                    .font(style::font_medium())
                    .width(Length::Fixed(220.0)),
                pick_list(
                    BatteryPolicyOption::ALL,
                    Some(BatteryPolicyOption::from_policy(policy.battery_policy)),
                    |opt| Message::SetBatteryPolicy(opt.to_policy()),
                )
                .style(style::clean_pick_list)
                .width(Length::Fixed(320.0)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ]
        .spacing(12),
    )
    .padding(20)
    .width(Length::Fill)
    .style(style::card(false));

    // 3. WASAPI Audio Reactivity & Auto-Mute Card
    let audio_policy = status
        .map(|s| s.audio.policy.clone())
        .unwrap_or_default();
    let audio_level_pct = status.map(|s| s.audio.level * 100.0).unwrap_or(0.0);
    let bass_pct = status.map(|s| s.audio.bass * 100.0).unwrap_or(0.0);
    let mid_pct = status.map(|s| s.audio.mid * 100.0).unwrap_or(0.0);
    let treble_pct = status.map(|s| s.audio.treble * 100.0).unwrap_or(0.0);
    let ext_audio = status
        .and_then(|s| s.audio.external_audio_app.as_deref())
        .unwrap_or("none");

    let audio_card = container(
        column![
            row![
                text("WASAPI Audio Reactivity & Auto-Mute")
                    .size(15)
                    .font(style::font_semibold()),
                Space::with_width(Length::Fill),
                text(format!("Peak {audio_level_pct:.0}% | External: {ext_audio}"))
                    .size(11)
                    .style(style::muted_text),
            ]
            .align_y(Alignment::Center),
            row![
                column![
                    text(format!("Bass {bass_pct:.0}%")).size(10).style(style::muted_text),
                    progress_bar(0.0..=100.0, bass_pct)
                        .height(Length::Fixed(5.0))
                        .style(style::clean_progress_bar),
                ]
                .spacing(4)
                .width(Length::Fill),
                column![
                    text(format!("Mid {mid_pct:.0}%")).size(10).style(style::muted_text),
                    progress_bar(0.0..=100.0, mid_pct)
                        .height(Length::Fixed(5.0))
                        .style(style::clean_progress_bar),
                ]
                .spacing(4)
                .width(Length::Fill),
                column![
                    text(format!("Treble {treble_pct:.0}%")).size(10).style(style::muted_text),
                    progress_bar(0.0..=100.0, treble_pct)
                        .height(Length::Fixed(5.0))
                        .style(style::clean_progress_bar),
                ]
                .spacing(4)
                .width(Length::Fill),
            ]
            .spacing(12),
            toggler(audio_policy.loopback_enabled)
                .label("Enable WASAPI loopback + 16-band FFT capture for audio-reactive shaders")
                .on_toggle(Message::ToggleAudioLoopback)
                .style(style::clean_toggler)
                .size(18),
            toggler(audio_policy.auto_mute_on_external_audio)
                .label("Auto-mute wallpaper audio whenever another application plays sound")
                .on_toggle(Message::ToggleAudioAutoMute)
                .style(style::clean_toggler)
                .size(18),
        ]
        .spacing(12),
    )
    .padding(20)
    .width(Length::Fill)
    .style(style::card(false));

    // 4. Startup & System Tray Card
    let (startup_badge_text, startup_badge_color) = if startup.disabled_by_windows {
        ("DISABLED IN TASK MANAGER", Color::from_rgb(0.96, 0.72, 0.28))
    } else if startup.enabled && !startup.matches_current_exe {
        ("PATH MISMATCH", Color::from_rgb(0.96, 0.72, 0.28))
    } else if startup.enabled {
        ("ENABLED", Color::from_rgb(0.16, 0.88, 0.70))
    } else {
        ("OFF", Color::from_rgb(0.55, 0.58, 0.66))
    };

    let startup_detail = if startup.disabled_by_windows {
        "Disabled in Windows Task Manager Startup Apps. Toggle on to re-enable Vesper Engine at logon."
            .to_string()
    } else if startup.enabled && !startup.matches_current_exe {
        format!(
            "Startup entry points to a different location ({}). Click Repair Startup Path to update it to this build.",
            startup.registered_command.as_deref().unwrap_or("unknown")
        )
    } else if startup.enabled {
        "Starts vesper-daemon automatically at Windows logon with the system tray icon active (zero idle UI RAM/VRAM)."
            .to_string()
    } else {
        "Enable to launch your live wallpaper and system tray icon automatically when you sign in to Windows."
            .to_string()
    };

    let mut startup_col = column![
        row![
            text("Startup & System Tray")
                .size(15)
                .font(style::font_semibold()),
            Space::with_width(Length::Fill),
            container(
                text(startup_badge_text)
                    .size(10)
                    .font(style::font_bold())
                    .color(startup_badge_color)
            )
            .padding(Padding::from([3, 10]))
            .style(style::pill(startup_badge_color)),
        ]
        .align_y(Alignment::Center),
        toggler(startup.enabled)
            .label("Start Vesper Engine with Windows (background daemon & system tray)")
            .on_toggle(Message::ToggleStartup)
            .style(style::clean_toggler)
            .size(18),
        text(startup_detail).size(12).style(style::muted_text),
        text(format!(
            "Closing this window exits the UI cleanly to free GPU/RAM while vesper-daemon remains active in the Windows system tray. Quick Switcher hotkey: {hotkey_label}."
        ))
        .size(11)
        .style(style::muted_text),
    ]
    .spacing(10);

    if startup.enabled && !startup.matches_current_exe {
        startup_col = startup_col.push(
            button(
                text("Repair Startup Path")
                    .size(12)
                    .font(style::font_semibold()),
            )
            .padding(Padding::from([7, 14]))
            .style(style::primary_button)
            .on_press(Message::ToggleStartup(true)),
        );
    }

    let startup_card = container(startup_col)
        .padding(20)
        .width(Length::Fill)
        .style(style::card(false));

    // 5. Appearance, WCAG Auto-Theming & Daemon Card
    let palette = status.map(|s| s.palette.clone()).unwrap_or_default();
    let auto_theme_dwm = status
        .map(|s| s.theme_policy.auto_theme_dwm)
        .unwrap_or(false);
    let accent_color = Color::from_rgb8(
        palette.accent_rgb[0],
        palette.accent_rgb[1],
        palette.accent_rgb[2],
    );

    let appearance_card = container(
        column![
            text("Appearance, WCAG Auto-Theming & System")
                .size(15)
                .font(style::font_semibold()),
            row![
                container(Space::new(30, 30)).style(style::swatch_box(accent_color)),
                column![
                    text(format!("Extracted Wallpaper Accent: {}", palette.accent_hex))
                        .size(13)
                        .font(style::font_medium()),
                    text(format!(
                        "WCAG 2.1 Dark {:.1}:1 ({}) | Light {:.1}:1 ({}) | DWM Sync: {}",
                        palette.contrast_on_dark,
                        if palette.wcag_aa_dark { "AA Pass" } else { "Low" },
                        palette.contrast_on_light,
                        if palette.wcag_aa_light { "AA Pass" } else { "Low" },
                        if palette.synced_to_dwm { "Active" } else { "Off" }
                    ))
                    .size(11)
                    .style(style::muted_text),
                ]
                .spacing(2),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            toggler(auto_theme_dwm)
                .label("Sync WCAG accent to Windows DWM (restores original color on disable/exit)")
                .on_toggle(Message::ToggleAutoThemeDwm)
                .style(style::clean_toggler)
                .size(18),
            row![
                text("Interface Theme")
                    .size(13)
                    .font(style::font_medium())
                    .width(Length::Fixed(220.0)),
                pick_list(
                    AppThemeChoice::ALL,
                    Some(theme_choice),
                    Message::ThemeChanged,
                )
                .style(style::clean_pick_list)
                .width(Length::Fixed(240.0)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            text(format!(
                "Hotkey: {hotkey_label} | Pipe: \\\\.\\pipe\\{pipe_name} | v{} ({install_mode}) | {update_status}",
                env!("CARGO_PKG_VERSION")
            ))
            .size(11)
            .style(style::muted_text),
            {
                let mut actions = row![
                    button(text("Start Daemon").size(12).font(style::font_semibold()))
                        .padding(Padding::from([8, 16]))
                        .style(style::primary_button)
                        .on_press(Message::StartDaemon),
                    button(
                        text(if update_checking {
                            "Checking..."
                        } else {
                            "Check for Updates"
                        })
                        .size(12)
                        .font(style::font_medium())
                    )
                    .padding(Padding::from([8, 15]))
                    .style(style::subtle_button)
                    .on_press_maybe(
                        (!update_checking && !update_installing).then_some(Message::CheckForUpdates)
                    ),
                ]
                .spacing(10);

                if let Some(upd) = available_update.filter(|u| u.update_available) {
                    let install_label = if update_installing {
                        format!("Installing v{}...", upd.latest_version)
                    } else {
                        format!("Download & Install v{}", upd.latest_version)
                    };
                    actions = actions.push(
                        button(text(install_label).size(12).font(style::font_semibold()))
                            .padding(Padding::from([8, 16]))
                            .style(style::primary_button)
                            .on_press_maybe((!update_installing).then_some(Message::InstallUpdate)),
                    );
                }

                actions = actions.push(
                    button(text("Stop Daemon").size(12).font(style::font_medium()))
                        .padding(Padding::from([8, 15]))
                        .style(style::danger_subtle_button)
                        .on_press(Message::StopDaemon),
                );
                actions
            },
        ]
        .spacing(13),
    )
    .padding(20)
    .width(Length::Fill)
    .style(style::card(false));

    column![
        hero,
        scrollable(
            column![perf_card, watcher_card, audio_card, startup_card, appearance_card]
                .spacing(14)
                .padding(Padding {
                    top: 2.0,
                    right: 10.0,
                    bottom: 24.0,
                    left: 0.0,
                }),
        )
        .style(style::thin_scrollable)
        .height(Length::Fill),
    ]
    .spacing(16)
    .height(Length::Fill)
    .into()
}
