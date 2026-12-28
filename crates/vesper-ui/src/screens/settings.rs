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
            Self::Pause => f.write_str("Pause immediately"),
            Self::Throttle30 => f.write_str("Limit to 30 FPS (pause in Battery Saver)"),
            Self::Throttle24 => f.write_str("Limit to 24 FPS (pause in Battery Saver)"),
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
    let policy = status.map(|s| s.watcher.policy.clone()).unwrap_or_default();
    let muted = status.map(|s| s.muted).unwrap_or(true);
    let measured_fps = status.map(|s| s.measured_fps).unwrap_or(0.0);
    let target_fps = status.map(|s| s.target_fps).unwrap_or(fps_slider).max(1);
    let fps_ratio = (measured_fps / target_fps as f32).clamp(0.0, 1.0) * 100.0;

    let hero = container(text("Settings").size(28).font(style::font_bold())).center_y(38);

    // 1. Performance & Playback Card
    let perf_card = container(
        column![
            row![
                text("Playback").size(16).font(style::font_semibold()),
                Space::with_width(Length::Fill),
                container(
                    text(format!("{measured_fps:.1} / {target_fps} FPS"))
                        .size(11)
                        .font(style::font_semibold())
                        .style(style::primary_text)
                )
                .padding(Padding::from([3, 10]))
                .style(style::badge(style::Badge::Accent)),
            ]
            .align_y(Alignment::Center),
            progress_bar(0.0..=100.0, fps_ratio)
                .height(Length::Fixed(5.0))
                .style(style::clean_progress_bar),
            Space::with_height(4),
            row![
                text(format!("Frame rate   ·   {fps_slider} FPS"))
                    .size(13)
                    .font(style::font_medium())
                    .width(Length::Fixed(190.0)),
                slider(15..=120, fps_slider, Message::FpsSliding)
                    .on_release(Message::FpsCommit)
                    .style(style::clean_slider),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            row![
                text(format!("Volume   ·   {volume_slider}%"))
                    .size(13)
                    .font(style::font_medium())
                    .width(Length::Fixed(190.0)),
                slider(0..=100, volume_slider, Message::VolumeSliding)
                    .on_release(Message::VolumeCommit)
                    .style(style::clean_slider),
                toggler(!muted)
                    .label(if muted { "Muted" } else { "Audio On" })
                    .on_toggle(|_| Message::ToggleMute)
                    .text_size(14)
                    .style(style::clean_toggler)
                    .size(18),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            row![
                text("Video scaling")
                    .size(13)
                    .font(style::font_medium())
                    .width(Length::Fixed(190.0)),
                pick_list(
                    VideoFitOption::ALL,
                    Some(VideoFitOption::from_fit(video_fit)),
                    |opt| Message::SetVideoFit(opt.to_fit()),
                )
                .text_size(13)
                .padding([8, 12])
                .style(style::clean_pick_list)
                .menu_style(style::menu)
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

    // 2. Automatic pausing Card
    let watcher_summary = if let Some(s) = status {
        let power = match (s.watcher.ac_power, s.watcher.battery_percent) {
            (Some(true), Some(p)) => format!("AC Power ({p}%)"),
            (Some(true), None) => "AC Power (Desktop)".into(),
            (Some(false), Some(p)) => format!("On Battery ({p}%)"),
            (Some(false), None) => "On Battery".into(),
            _ => "Power Unknown".into(),
        };
        let fs = s.watcher.fullscreen_source.as_deref().unwrap_or("none");
        format!(
            "{power}   ·   Fullscreen app   {fs}   ·   {}",
            if s.watcher.session_locked {
                "Locked"
            } else {
                "Unlocked"
            }
        )
    } else {
        "Watcher telemetry available when vesper-daemon is running.".into()
    };

    let watcher_card = container(
        column![
            text("Automatic pausing")
                .size(16)
                .font(style::font_semibold()),
            text(watcher_summary).size(12).style(style::muted_text),
            Space::with_height(2),
            toggler(policy.pause_on_fullscreen)
                .label("Pause for fullscreen apps and borderless games")
                .on_toggle(Message::TogglePauseOnFullscreen)
                .text_size(14)
                .style(style::clean_toggler)
                .size(18),
            toggler(policy.pause_on_quns_busy)
                .label("Pause during presentations")
                .on_toggle(Message::TogglePauseOnQunsBusy)
                .text_size(14)
                .style(style::clean_toggler)
                .size(18),
            toggler(policy.pause_on_session_lock)
                .label("Pause when Windows is locked")
                .on_toggle(Message::TogglePauseOnSessionLock)
                .text_size(14)
                .style(style::clean_toggler)
                .size(18),
            row![
                text("On battery")
                    .size(13)
                    .font(style::font_medium())
                    .width(Length::Fixed(190.0)),
                pick_list(
                    BatteryPolicyOption::ALL,
                    Some(BatteryPolicyOption::from_policy(policy.battery_policy)),
                    |opt| Message::SetBatteryPolicy(opt.to_policy()),
                )
                .text_size(13)
                .padding([8, 12])
                .style(style::clean_pick_list)
                .menu_style(style::menu)
                .width(Length::Fixed(310.0)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ]
        .spacing(12),
    )
    .padding(20)
    .width(Length::Fill)
    .style(style::card(false));

    // 3. Audio Card
    let audio_policy = status.map(|s| s.audio.policy.clone()).unwrap_or_default();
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
                text("Audio").size(16).font(style::font_semibold()),
                Space::with_width(Length::Fill),
                text(format!(
                    "Peak {audio_level_pct:.0}%   ·   Other audio   {ext_audio}"
                ))
                .size(11)
                .style(style::muted_text),
            ]
            .align_y(Alignment::Center),
            row![
                column![
                    text(format!("Bass {bass_pct:.0}%"))
                        .size(11)
                        .style(style::muted_text),
                    progress_bar(0.0..=100.0, bass_pct)
                        .height(Length::Fixed(5.0))
                        .style(style::clean_progress_bar),
                ]
                .spacing(4)
                .width(Length::Fill),
                column![
                    text(format!("Mid {mid_pct:.0}%"))
                        .size(11)
                        .style(style::muted_text),
                    progress_bar(0.0..=100.0, mid_pct)
                        .height(Length::Fixed(5.0))
                        .style(style::clean_progress_bar),
                ]
                .spacing(4)
                .width(Length::Fill),
                column![
                    text(format!("Treble {treble_pct:.0}%"))
                        .size(11)
                        .style(style::muted_text),
                    progress_bar(0.0..=100.0, treble_pct)
                        .height(Length::Fixed(5.0))
                        .style(style::clean_progress_bar),
                ]
                .spacing(4)
                .width(Length::Fill),
            ]
            .spacing(12),
            toggler(audio_policy.loopback_enabled)
                .label("Use system audio for reactive shaders")
                .on_toggle(Message::ToggleAudioLoopback)
                .text_size(14)
                .style(style::clean_toggler)
                .size(18),
            toggler(audio_policy.auto_mute_on_external_audio)
                .label("Mute wallpapers while another app plays audio")
                .on_toggle(Message::ToggleAudioAutoMute)
                .text_size(14)
                .style(style::clean_toggler)
                .size(18),
        ]
        .spacing(12),
    )
    .padding(20)
    .width(Length::Fill)
    .style(style::card(false));

    // 4. Startup Card
    let (startup_badge_text, startup_badge) = if startup.disabled_by_windows {
        ("Disabled in Task Manager", style::Badge::Warning)
    } else if startup.enabled && !startup.matches_current_exe {
        ("Path mismatch", style::Badge::Warning)
    } else if startup.enabled {
        ("Enabled", style::Badge::Accent)
    } else {
        ("Off", style::Badge::Neutral)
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
        "Your wallpaper and system tray controls start with Windows.".to_string()
    } else {
        "Turn this on to start your wallpaper and system tray controls with Windows.".to_string()
    };

    let mut startup_col = column![
        row![
            text("Startup")
                .size(16)
                .font(style::font_semibold()),
            Space::with_width(Length::Fill),
            container(
                text(startup_badge_text)
                    .size(12)
                    .font(style::font_semibold())
            )
            .padding(Padding::from([3, 10]))
            .style(style::badge(startup_badge)),
        ]
        .align_y(Alignment::Center),
        toggler(startup.enabled)
            .label("Start Vesper Engine when I sign in")
            .on_toggle(Message::ToggleStartup)
            .text_size(14)
            .style(style::clean_toggler)
            .size(18),
        text(startup_detail).size(12).style(style::muted_text),
        text(format!(
            "Closing this window keeps your wallpaper running. Press {hotkey_label} to open the Quick Switcher."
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
            text("Appearance")
                .size(16)
                .font(style::font_semibold()),
            row![
                container(Space::new(30, 30)).style(style::swatch_box(accent_color)),
                column![
                    text(format!("Wallpaper accent   ·   {}", palette.accent_hex))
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
                .label("Use the wallpaper accent in Windows. Turning this off restores the original color.")
                .on_toggle(Message::ToggleAutoThemeDwm)
                .text_size(14)
                .style(style::clean_toggler)
                .size(18),
            row![
                text("Interface theme")
                    .size(13)
                    .font(style::font_medium())
                    .width(Length::Fixed(190.0)),
                pick_list(
                    AppThemeChoice::ALL,
                    Some(theme_choice),
                    Message::ThemeChanged,
                )
                .text_size(13)
                .padding([8, 12])
                .style(style::clean_pick_list)
                .menu_style(style::menu)
                .width(Length::Fixed(240.0)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ]
        .spacing(13),
    )
    .padding(20)
    .width(Length::Fill)
    .style(style::card(false));

    let system_card = container(
        column![
            text("Engine & updates").size(16).font(style::font_semibold()),
            text(format!(
                "Hotkey: {hotkey_label} | Pipe: \\\\.\\pipe\\{pipe_name} | v{} ({install_mode}) | {update_status}",
                env!("CARGO_PKG_VERSION")
            ))
            .size(11)
            .style(style::muted_text),
            {
                let mut actions = row![
                    button(
                        text(if update_checking {
                            "Checking..."
                        } else {
                            "Check for updates"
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
                        format!("Download & install v{}", upd.latest_version)
                    };
                    actions = actions.push(
                        button(text(install_label).size(12).font(style::font_semibold()))
                            .padding(Padding::from([8, 16]))
                            .style(style::primary_button)
                            .on_press_maybe((!update_installing).then_some(Message::InstallUpdate)),
                    );
                }

                if status.is_some() {
                    actions.push(
                        button(text("Stop daemon").size(12).font(style::font_medium()))
                            .padding([8, 15])
                            .style(style::danger_subtle_button)
                            .on_press(Message::StopDaemon)
                    )
                } else {
                    actions.push(
                        button(text("Start daemon").size(12).font(style::font_medium()))
                            .padding([8, 15])
                            .style(style::subtle_button)
                            .on_press(Message::StartDaemon)
                    )
                }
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
            column![
                perf_card,
                watcher_card,
                audio_card,
                startup_card,
                appearance_card,
                system_card
            ]
            .spacing(14)
            .padding(Padding {
                top: 2.0,
                right: 10.0,
                bottom: 24.0,
                left: 0.0,
            }),
        )
        .direction(style::vertical_scroll())
        .style(style::thin_scrollable)
        .height(Length::Fill),
    ]
    .spacing(16)
    .height(Length::Fill)
    .into()
}
