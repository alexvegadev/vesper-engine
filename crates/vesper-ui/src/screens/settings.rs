use std::fmt;

use iced::widget::{
    Space, button, column, container, horizontal_rule, pick_list, progress_bar, row, scrollable,
    slider, text, toggler,
};
use iced::{Alignment, Element, Length, Padding};
use vesper_protocol::{BatteryPolicy, DaemonStatus, VideoFit};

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
    pipe_name: &'a str,
    hotkey_label: &'a str,
    theme_choice: AppThemeChoice,
    video_fit: VideoFit,
    fps_slider: u32,
    volume_slider: u8,
) -> Element<'a, Message> {
    let policy = status
        .map(|s| s.watcher.policy.clone())
        .unwrap_or_default();
    let muted = status.map(|s| s.muted).unwrap_or(true);
    let measured_fps = status.map(|s| s.measured_fps).unwrap_or(0.0);
    let target_fps = status.map(|s| s.target_fps).unwrap_or(fps_slider).max(1);
    let fps_ratio = (measured_fps / target_fps as f32).clamp(0.0, 1.0) * 100.0;

    // 1. Performance & Playback Card (uses slider.on_release so dragging is 100% smooth & lag-free!)
    let perf_card = container(
        column![
            row![
                text("Performance & Video Playback").size(16),
                Space::with_width(Length::Fill),
                text(format!("Live: {measured_fps:.1} / {target_fps} FPS"))
                    .size(12)
                    .style(style::primary_text),
            ]
            .align_y(Alignment::Center),
            progress_bar(0.0..=100.0, fps_ratio)
                .height(Length::Fixed(6.0))
                .style(style::clean_progress_bar),
            Space::with_height(4),
            row![
                text(format!("Target Frame Rate: {fps_slider} FPS"))
                    .size(13)
                    .width(Length::Fixed(210.0)),
                slider(15..=120, fps_slider, Message::FpsSliding)
                    .on_release(Message::FpsCommit)
                    .style(style::clean_slider),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            row![
                text(format!("Video Volume: {volume_slider}%"))
                    .size(13)
                    .width(Length::Fixed(210.0)),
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
                    .width(Length::Fixed(210.0)),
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
        .spacing(12),
    )
    .padding(18)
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
        format!("Live signals: {power} · Fullscreen: {fs} · Locked: {}", s.watcher.session_locked)
    } else {
        "Watcher telemetry available when vesper-daemon is running.".into()
    };

    let watcher_card = container(
        column![
            text("Win32 Resource Watcher").size(16),
            text(watcher_summary)
                .size(12)
                .style(|t| iced::widget::text::Style {
                    color: Some(style::muted_text_color(t)),
                }),
            horizontal_rule(1),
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
                    .width(Length::Fixed(210.0)),
                pick_list(
                    BatteryPolicyOption::ALL,
                    Some(BatteryPolicyOption::from_policy(policy.battery_policy)),
                    |opt| Message::SetBatteryPolicy(opt.to_policy()),
                )
                .style(style::clean_pick_list)
                .width(Length::Fixed(310.0)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ]
        .spacing(12),
    )
    .padding(18)
    .width(Length::Fill)
    .style(style::card(false));

    // 3. WASAPI Audio Reactivity & Auto-Mute Card
    let audio_policy = status
        .map(|s| s.audio.policy.clone())
        .unwrap_or_default();
    let audio_level_pct = status.map(|s| s.audio.level * 100.0).unwrap_or(0.0);
    let audio_telemetry = if let Some(s) = status {
        let ext = s
            .audio
            .external_audio_app
            .as_deref()
            .unwrap_or("none");
        format!(
            "WASAPI loopback: {} · Bass {:.0}% · Mid {:.0}% · Treble {:.0}% · External audio: {ext}{}",
            if s.audio.loopback_active { "active" } else { "idle" },
            s.audio.bass * 100.0,
            s.audio.mid * 100.0,
            s.audio.treble * 100.0,
            if s.audio.auto_muted { " (auto-muted)" } else { "" }
        )
    } else {
        "Start vesper-daemon to view real-time WASAPI audio telemetry.".into()
    };

    let audio_card = container(
        column![
            row![
                text("WASAPI Audio Reactivity & Auto-Mute").size(16),
                Space::with_width(Length::Fill),
                text(format!("Level: {audio_level_pct:.0}%"))
                    .size(12)
                    .style(style::primary_text),
            ]
            .align_y(Alignment::Center),
            progress_bar(0.0..=100.0, audio_level_pct)
                .height(Length::Fixed(6.0))
                .style(style::clean_progress_bar),
            text(audio_telemetry).size(12).style(style::muted_text),
            horizontal_rule(1),
            toggler(audio_policy.loopback_enabled)
                .label("Enable WASAPI loopback + FFT capture for audio-reactive shaders")
                .on_toggle(Message::ToggleAudioLoopback)
                .style(style::clean_toggler)
                .size(18),
            toggler(audio_policy.auto_mute_on_external_audio)
                .label("Auto-mute wallpaper audio whenever another application plays sound")
                .on_toggle(Message::ToggleAudioAutoMute)
                .style(style::clean_toggler)
                .size(18),
        ]
        .spacing(11),
    )
    .padding(18)
    .width(Length::Fill)
    .style(style::card(false));

    // 4. Appearance, WCAG Auto-Theming & Daemon Card
    let palette = status.map(|s| s.palette.clone()).unwrap_or_default();
    let auto_theme_dwm = status
        .map(|s| s.theme_policy.auto_theme_dwm)
        .unwrap_or(false);
    let accent_color = iced::Color::from_rgb8(
        palette.accent_rgb[0],
        palette.accent_rgb[1],
        palette.accent_rgb[2],
    );
    let palette_swatch = container(Space::new(28, 28)).style(move |_t| container::Style {
        background: Some(iced::Background::Color(accent_color)),
        border: iced::Border {
            color: iced::Color::from_rgba(1.0, 1.0, 1.0, 0.35),
            width: 1.0,
            radius: iced::border::Radius::new(8.0),
        },
        ..Default::default()
    });

    let appearance_card = container(
        column![
            text("Appearance, WCAG Auto-Theming & Daemon").size(16),
            row![
                palette_swatch,
                column![
                    text(format!("Extracted Accent: {}", palette.accent_hex)).size(13),
                    text(format!(
                        "WCAG 2.1 Contrast — Dark: {:.1}:1 ({}) · Light: {:.1}:1 ({}) · DWM Sync: {}",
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
                .label("Sync WCAG accent to Windows DWM (restores original accent on exit)")
                .on_toggle(Message::ToggleAutoThemeDwm)
                .style(style::clean_toggler)
                .size(18),
            horizontal_rule(1),
            row![
                text("Interface Theme")
                    .size(13)
                    .width(Length::Fixed(210.0)),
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
                "Quick Switcher Hotkey: {hotkey_label} · Named Pipe: \\\\.\\pipe\\{pipe_name}"
            ))
            .size(12)
            .style(style::muted_text),
            row![
                button(text("Start Daemon").size(13))
                    .padding(Padding::from([8, 16]))
                    .style(style::primary_button)
                    .on_press(Message::StartDaemon),
                button(text("Stop Background Daemon").size(13))
                    .padding(Padding::from([8, 16]))
                    .style(style::danger_subtle_button)
                    .on_press(Message::StopDaemon),
            ]
            .spacing(10),
        ]
        .spacing(12),
    )
    .padding(18)
    .width(Length::Fill)
    .style(style::card(false));

    scrollable(
        column![perf_card, watcher_card, audio_card, appearance_card]
            .spacing(14)
            .padding(Padding {
                top: 2.0,
                right: 10.0,
                bottom: 20.0,
                left: 0.0,
            }),
    )
    .style(style::thin_scrollable)
    .height(Length::Fill)
    .into()
}
