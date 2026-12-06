use std::fmt;

use iced::border::Radius;
use iced::widget::{button, container, pick_list, progress_bar, scrollable, slider, text_input, toggler};
use iced::{Background, Border, Color, Shadow, Theme, Vector};

/// Selectable application themes (all widget styles derive from `theme.palette()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppThemeChoice {
    #[default]
    VesperMidnight,
    TokyoNight,
    CatppuccinMocha,
    Nord,
    Daylight,
}

impl AppThemeChoice {
    pub const ALL: &'static [AppThemeChoice] = &[
        Self::VesperMidnight,
        Self::TokyoNight,
        Self::CatppuccinMocha,
        Self::Nord,
        Self::Daylight,
    ];

    pub fn to_theme(self) -> Theme {
        match self {
            Self::VesperMidnight => Theme::custom(
                "Vesper Midnight".to_string(),
                iced::theme::Palette {
                    background: Color::from_rgb(0.055, 0.060, 0.092),
                    text: Color::from_rgb(0.935, 0.945, 0.980),
                    primary: Color::from_rgb(0.16, 0.85, 0.69),
                    success: Color::from_rgb(0.20, 0.84, 0.58),
                    danger: Color::from_rgb(0.92, 0.34, 0.42),
                },
            ),
            Self::TokyoNight => Theme::TokyoNight,
            Self::CatppuccinMocha => Theme::CatppuccinMocha,
            Self::Nord => Theme::Nord,
            Self::Daylight => Theme::Light,
        }
    }
}

impl fmt::Display for AppThemeChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::VesperMidnight => f.write_str("Vesper Midnight"),
            Self::TokyoNight => f.write_str("Tokyo Night"),
            Self::CatppuccinMocha => f.write_str("Catppuccin Mocha"),
            Self::Nord => f.write_str("Nord"),
            Self::Daylight => f.write_str("Daylight (Light)"),
        }
    }
}

/// Semantic text styles derived dynamically from the active theme palette.
pub fn primary_text(theme: &Theme) -> iced::widget::text::Style {
    iced::widget::text::Style {
        color: Some(theme.palette().primary),
    }
}

pub fn muted_text(theme: &Theme) -> iced::widget::text::Style {
    iced::widget::text::Style {
        color: Some(muted_text_color(theme)),
    }
}

/// Subtle muted text color derived dynamically from the active theme palette.
pub fn muted_text_color(theme: &Theme) -> Color {
    let p = theme.palette();
    Color {
        a: 0.62,
        ..p.text
    }
}

/// Subtle border color derived dynamically from the active theme.
pub fn subtle_border(theme: &Theme) -> Color {
    let ext = theme.extended_palette();
    if ext.is_dark {
        Color::from_rgba(1.0, 1.0, 1.0, 0.09)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.11)
    }
}

pub fn window_frame(maximized: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme: &Theme| {
        let ext = theme.extended_palette();
        let p = theme.palette();
        let radius = if maximized { 0.0 } else { 14.0 };
        let border_color = if ext.is_dark {
            Color { a: 0.24, ..p.primary }
        } else {
            subtle_border(theme)
        };
        container::Style {
            background: Some(Background::Color(ext.background.base.color)),
            text_color: Some(ext.background.base.text),
            border: Border {
                color: if maximized {
                    Color::TRANSPARENT
                } else {
                    border_color
                },
                width: if maximized { 0.0 } else { 1.2 },
                radius: Radius::new(radius),
            },
            ..Default::default()
        }
    }
}

pub fn titlebar_surface(maximized: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme: &Theme| {
        let ext = theme.extended_palette();
        let base = ext.background.base.color;
        let top = if ext.is_dark {
            Color::from_rgb(
                (base.r * 0.72).max(0.015),
                (base.g * 0.74).max(0.018),
                (base.b * 0.80).max(0.028),
            )
        } else {
            ext.background.weak.color
        };
        let top_radius = if maximized { 0.0 } else { 13.0 };
        container::Style {
            background: Some(Background::Color(top)),
            border: Border {
                color: subtle_border(theme),
                width: 0.0,
                radius: Radius {
                    top_left: top_radius,
                    top_right: top_radius,
                    bottom_right: 0.0,
                    bottom_left: 0.0,
                },
            },
            ..Default::default()
        }
    }
}

pub fn brand_dot(theme: &Theme) -> container::Style {
    let p = theme.palette();
    container::Style {
        background: Some(Background::Color(p.primary)),
        border: Border {
            color: Color { a: 0.45, ..p.primary },
            width: 2.0,
            radius: Radius::new(999.0),
        },
        ..Default::default()
    }
}

pub fn window_control_button(theme: &Theme, status: button::Status) -> button::Style {
    let ext = theme.extended_palette();
    let p = theme.palette();
    let bg = match status {
        button::Status::Hovered => ext.background.strong.color,
        button::Status::Pressed => ext.background.weak.color,
        _ => Color::TRANSPARENT,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: if matches!(status, button::Status::Hovered) {
            p.text
        } else {
            muted_text_color(theme)
        },
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::new(7.0),
        },
        ..Default::default()
    }
}

pub fn window_close_button(theme: &Theme, status: button::Status) -> button::Style {
    let p = theme.palette();
    let (bg, fg) = match status {
        button::Status::Hovered => (p.danger, Color::WHITE),
        button::Status::Pressed => (Color { a: 0.78, ..p.danger }, Color::WHITE),
        _ => (Color::TRANSPARENT, muted_text_color(theme)),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: fg,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::new(7.0),
        },
        ..Default::default()
    }
}

pub fn sidebar_surface(maximized: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme: &Theme| {
        let ext = theme.extended_palette();
        let base = ext.background.base.color;
        let sidebar_bg = if ext.is_dark {
            Color::from_rgb(
                (base.r * 0.78).max(0.02),
                (base.g * 0.78).max(0.02),
                (base.b * 0.82).max(0.03),
            )
        } else {
            ext.background.weak.color
        };

        container::Style {
            background: Some(Background::Color(sidebar_bg)),
            border: Border {
                color: subtle_border(theme),
                width: 0.0,
                radius: Radius {
                    top_left: 0.0,
                    top_right: 0.0,
                    bottom_right: 0.0,
                    bottom_left: if maximized { 0.0 } else { 13.0 },
                },
            },
            ..Default::default()
        }
    }
}

pub fn card(highlighted: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme: &Theme| {
        let ext = theme.extended_palette();
        let p = theme.palette();
        let bg = if highlighted {
            ext.background.strong.color
        } else {
            ext.background.weak.color
        };
        let border_color = if highlighted {
            Color { a: 0.72, ..p.primary }
        } else {
            subtle_border(theme)
        };

        container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: border_color,
                width: if highlighted { 1.5 } else { 1.0 },
                radius: Radius::new(14.0),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if ext.is_dark { 0.24 } else { 0.08 }),
                offset: Vector::new(0.0, 4.0),
                blur_radius: 10.0,
            },
            ..Default::default()
        }
    }
}

pub fn hud_shell(theme: &Theme) -> container::Style {
    let ext = theme.extended_palette();
    let p = theme.palette();
    let bg = Color {
        a: 0.95,
        ..ext.background.base.color
    };
    container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: Color { a: 0.62, ..p.primary },
            width: 1.5,
            radius: Radius::new(18.0),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.50),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 20.0,
        },
        ..Default::default()
    }
}

pub fn pill(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme: &Theme| container::Style {
        background: Some(Background::Color(Color { a: 0.16, ..color })),
        border: Border {
            color: Color { a: 0.45, ..color },
            width: 1.0,
            radius: Radius::new(999.0),
        },
        ..Default::default()
    }
}

pub fn tooltip_box(theme: &Theme) -> container::Style {
    let ext = theme.extended_palette();
    container::Style {
        background: Some(Background::Color(ext.background.strong.color)),
        text_color: Some(ext.background.strong.text),
        border: Border {
            color: subtle_border(theme),
            width: 1.0,
            radius: Radius::new(8.0),
        },
        ..Default::default()
    }
}

pub fn nav_button(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme: &Theme, status| {
        let p = theme.palette();
        let ext = theme.extended_palette();
        let bg = if active {
            Color { a: 0.18, ..p.primary }
        } else if matches!(status, button::Status::Hovered) {
            Color {
                a: 0.55,
                ..ext.background.weak.color
            }
        } else {
            Color::TRANSPARENT
        };

        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if active { p.primary } else { p.text },
            border: Border {
                color: if active {
                    Color { a: 0.42, ..p.primary }
                } else {
                    Color::TRANSPARENT
                },
                width: 1.0,
                radius: Radius::new(10.0),
            },
            ..Default::default()
        }
    }
}

pub fn primary_button(theme: &Theme, status: button::Status) -> button::Style {
    let ext = theme.extended_palette();
    let (bg, text_color) = match status {
        button::Status::Hovered => (ext.primary.strong.color, ext.primary.strong.text),
        button::Status::Pressed => (ext.primary.weak.color, ext.primary.weak.text),
        button::Status::Disabled => (
            Color {
                a: 0.35,
                ..ext.primary.base.color
            },
            ext.primary.base.text,
        ),
        button::Status::Active => (ext.primary.base.color, ext.primary.base.text),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::new(9.0),
        },
        ..Default::default()
    }
}

pub fn subtle_button(theme: &Theme, status: button::Status) -> button::Style {
    let ext = theme.extended_palette();
    let p = theme.palette();
    let bg = match status {
        button::Status::Hovered => ext.background.strong.color,
        button::Status::Pressed => ext.background.weak.color,
        _ => Color {
            a: 0.65,
            ..ext.background.weak.color
        },
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: p.text,
        border: Border {
            color: subtle_border(theme),
            width: 1.0,
            radius: Radius::new(9.0),
        },
        ..Default::default()
    }
}

pub fn danger_subtle_button(theme: &Theme, status: button::Status) -> button::Style {
    let p = theme.palette();
    let bg = match status {
        button::Status::Hovered => Color { a: 0.22, ..p.danger },
        button::Status::Pressed => Color { a: 0.30, ..p.danger },
        _ => Color { a: 0.10, ..p.danger },
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: p.danger,
        border: Border {
            color: Color { a: 0.38, ..p.danger },
            width: 1.0,
            radius: Radius::new(9.0),
        },
        ..Default::default()
    }
}

pub fn hud_row_button(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme: &Theme, status| {
        let p = theme.palette();
        let ext = theme.extended_palette();
        let bg = if selected {
            Color { a: 0.20, ..p.primary }
        } else if matches!(status, button::Status::Hovered) {
            ext.background.weak.color
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: p.text,
            border: Border {
                color: if selected {
                    Color { a: 0.55, ..p.primary }
                } else {
                    Color::TRANSPARENT
                },
                width: 1.0,
                radius: Radius::new(11.0),
            },
            ..Default::default()
        }
    }
}

pub fn search_input(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let p = theme.palette();
    let ext = theme.extended_palette();
    let border_color = match status {
        text_input::Status::Focused => p.primary,
        text_input::Status::Hovered => Color { a: 0.45, ..p.primary },
        _ => subtle_border(theme),
    };
    text_input::Style {
        background: Background::Color(ext.background.weak.color),
        border: Border {
            color: border_color,
            width: 1.2,
            radius: Radius::new(10.0),
        },
        icon: muted_text_color(theme),
        placeholder: muted_text_color(theme),
        value: p.text,
        selection: Color { a: 0.35, ..p.primary },
    }
}

pub fn clean_slider(theme: &Theme, status: slider::Status) -> slider::Style {
    let p = theme.palette();
    let ext = theme.extended_palette();
    let handle_bg = match status {
        slider::Status::Dragged => ext.primary.strong.color,
        slider::Status::Hovered => p.primary,
        slider::Status::Active => p.primary,
    };
    slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Background::Color(p.primary),
                Background::Color(ext.background.strong.color),
            ),
            width: 5.0,
            border: Border {
                radius: Radius::new(999.0),
                ..Default::default()
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius: 8.0 },
            background: Background::Color(handle_bg),
            border_width: 2.0,
            border_color: ext.background.base.color,
        },
    }
}

pub fn clean_toggler(theme: &Theme, status: toggler::Status) -> toggler::Style {
    let p = theme.palette();
    let ext = theme.extended_palette();
    let is_toggled = matches!(
        status,
        toggler::Status::Active { is_toggled: true }
            | toggler::Status::Hovered { is_toggled: true }
    );
    toggler::Style {
        background: if is_toggled {
            p.primary
        } else {
            ext.background.strong.color
        },
        background_border_width: 1.0,
        background_border_color: if is_toggled {
            Color::TRANSPARENT
        } else {
            subtle_border(theme)
        },
        foreground: if is_toggled {
            ext.primary.base.text
        } else {
            p.text
        },
        foreground_border_width: 0.0,
        foreground_border_color: Color::TRANSPARENT,
    }
}

pub fn clean_pick_list(theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let p = theme.palette();
    let ext = theme.extended_palette();
    let border_color = match status {
        pick_list::Status::Opened | pick_list::Status::Hovered => p.primary,
        pick_list::Status::Active => subtle_border(theme),
    };
    pick_list::Style {
        text_color: p.text,
        placeholder_color: muted_text_color(theme),
        handle_color: muted_text_color(theme),
        background: Background::Color(ext.background.weak.color),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: Radius::new(9.0),
        },
    }
}

pub fn clean_progress_bar(theme: &Theme) -> progress_bar::Style {
    let p = theme.palette();
    let ext = theme.extended_palette();
    progress_bar::Style {
        background: Background::Color(ext.background.strong.color),
        bar: Background::Color(p.primary),
        border: Border {
            radius: Radius::new(999.0),
            ..Default::default()
        },
    }
}

pub fn thin_scrollable(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let mut base = scrollable::default(theme, status);
    base.container = container::Style::default();
    base
}
