use iced::border::Radius;
use iced::widget::{button, container, text_input};
use iced::{Background, Border, Color, Shadow, Theme, Vector};

pub const BG_BASE: Color = Color::from_rgb(0.062, 0.068, 0.102);
pub const BG_SIDEBAR: Color = Color::from_rgb(0.048, 0.053, 0.082);
pub const BG_CARD: Color = Color::from_rgb(0.095, 0.105, 0.155);
pub const BG_CARD_HOVER: Color = Color::from_rgb(0.125, 0.138, 0.200);
pub const BG_HUD: Color = Color::from_rgba(0.068, 0.075, 0.118, 0.94);

pub const BORDER_SUBTLE: Color = Color::from_rgba(1.0, 1.0, 1.0, 0.08);
pub const BORDER_ACCENT: Color = Color::from_rgba(0.24, 0.85, 0.72, 0.55);

pub const ACCENT_EMERALD: Color = Color::from_rgb(0.15, 0.84, 0.68);
pub const ACCENT_VIOLET: Color = Color::from_rgb(0.49, 0.36, 0.96);
pub const ACCENT_AMBER: Color = Color::from_rgb(0.96, 0.72, 0.28);
pub const ACCENT_DANGER: Color = Color::from_rgb(0.90, 0.32, 0.38);

pub const TEXT_PRIMARY: Color = Color::from_rgb(0.94, 0.95, 0.98);
pub const TEXT_MUTED: Color = Color::from_rgb(0.60, 0.64, 0.74);

pub fn app_theme() -> Theme {
    Theme::custom(
        "Vesper Midnight".to_string(),
        iced::theme::Palette {
            background: BG_BASE,
            text: TEXT_PRIMARY,
            primary: ACCENT_EMERALD,
            success: ACCENT_EMERALD,
            danger: ACCENT_DANGER,
        },
    )
}

pub fn sidebar_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_SIDEBAR)),
        border: Border {
            color: BORDER_SUBTLE,
            width: 1.0,
            radius: Radius::new(0.0),
        },
        ..Default::default()
    }
}

pub fn card_style(highlighted: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme: &Theme| container::Style {
        background: Some(Background::Color(if highlighted {
            BG_CARD_HOVER
        } else {
            BG_CARD
        })),
        border: Border {
            color: if highlighted {
                BORDER_ACCENT
            } else {
                BORDER_SUBTLE
            },
            width: if highlighted { 1.5 } else { 1.0 },
            radius: Radius::new(12.0),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.25),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 12.0,
        },
        ..Default::default()
    }
}

pub fn hud_shell_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_HUD)),
        border: Border {
            color: BORDER_ACCENT,
            width: 1.5,
            radius: Radius::new(16.0),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.55),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 28.0,
        },
        ..Default::default()
    }
}

pub fn pill_style(color: Color) -> impl Fn(&Theme) -> container::Style {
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

pub fn swatch_style(rgb: [u8; 3]) -> impl Fn(&Theme) -> container::Style {
    let color = Color::from_rgb8(rgb[0], rgb[1], rgb[2]);
    move |_theme: &Theme| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.25),
            width: 1.0,
            radius: Radius::new(8.0),
        },
        ..Default::default()
    }
}

pub fn nav_button_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = if active {
            Color {
                a: 0.18,
                ..ACCENT_EMERALD
            }
        } else if matches!(status, button::Status::Hovered) {
            Color::from_rgba(1.0, 1.0, 1.0, 0.06)
        } else {
            Color::TRANSPARENT
        };

        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if active { ACCENT_EMERALD } else { TEXT_PRIMARY },
            border: Border {
                color: if active {
                    Color {
                        a: 0.35,
                        ..ACCENT_EMERALD
                    }
                } else {
                    Color::TRANSPARENT
                },
                width: 1.0,
                radius: Radius::new(8.0),
            },
            ..Default::default()
        }
    }
}

pub fn primary_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => Color::from_rgb(0.22, 0.90, 0.74),
        button::Status::Pressed => Color::from_rgb(0.11, 0.70, 0.56),
        _ => ACCENT_EMERALD,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::from_rgb(0.03, 0.06, 0.08),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::new(8.0),
        },
        ..Default::default()
    }
}

pub fn subtle_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => Color::from_rgba(1.0, 1.0, 1.0, 0.12),
        button::Status::Pressed => Color::from_rgba(1.0, 1.0, 1.0, 0.08),
        _ => Color::from_rgba(1.0, 1.0, 1.0, 0.05),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: TEXT_PRIMARY,
        border: Border {
            color: BORDER_SUBTLE,
            width: 1.0,
            radius: Radius::new(8.0),
        },
        ..Default::default()
    }
}

pub fn hud_row_button_style(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = if selected {
            Color {
                a: 0.20,
                ..ACCENT_VIOLET
            }
        } else if matches!(status, button::Status::Hovered) {
            Color::from_rgba(1.0, 1.0, 1.0, 0.07)
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: TEXT_PRIMARY,
            border: Border {
                color: if selected {
                    Color {
                        a: 0.6,
                        ..ACCENT_VIOLET
                    }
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

pub fn search_input_style(_theme: &Theme, status: text_input::Status) -> text_input::Style {
    let border_color = match status {
        text_input::Status::Focused => ACCENT_EMERALD,
        text_input::Status::Hovered => Color::from_rgba(1.0, 1.0, 1.0, 0.22),
        _ => BORDER_SUBTLE,
    };
    text_input::Style {
        background: Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.28)),
        border: Border {
            color: border_color,
            width: 1.2,
            radius: Radius::new(10.0),
        },
        icon: TEXT_MUTED,
        placeholder: TEXT_MUTED,
        value: TEXT_PRIMARY,
        selection: Color {
            a: 0.35,
            ..ACCENT_EMERALD
        },
    }
}
