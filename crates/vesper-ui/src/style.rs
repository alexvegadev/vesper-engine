use std::fmt;

use iced::border::Radius;
use iced::font::{self, Font};
use iced::gradient;
use iced::widget::{
    button, container, pick_list, progress_bar, scrollable, slider, text_input, toggler,
};
use iced::{Background, Border, Color, Radians, Shadow, Theme, Vector};

/// Primary native Windows UI font.
///
/// Pinned explicitly to `"Segoe UI"` so `cosmic-text`/`fontdb` never falls back to
/// unrelated system symbol fonts (such as `Marlett`, which has OpenType weight 500).
pub const UI_FONT: Font = Font::with_name("Segoe UI");

/// Modern typography weight helpers using weights that Windows `Segoe UI` actually ships
/// (`Normal` 400, `Semibold` 600, `Bold` 700; `Segoe UI` has no `Medium` 500 face).
pub fn font_bold() -> Font {
    Font {
        weight: font::Weight::Bold,
        ..UI_FONT
    }
}

pub fn font_semibold() -> Font {
    Font {
        weight: font::Weight::Semibold,
        ..UI_FONT
    }
}

pub fn font_medium() -> Font {
    Font {
        weight: font::Weight::Normal,
        ..UI_FONT
    }
}

/// Selectable application themes (all widget styles derive dynamically from `theme.palette()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppThemeChoice {
    #[default]
    VesperObsidian,
    TokyoNight,
    CatppuccinMocha,
    Nord,
    Daylight,
}

impl AppThemeChoice {
    pub const ALL: &'static [AppThemeChoice] = &[
        Self::VesperObsidian,
        Self::TokyoNight,
        Self::CatppuccinMocha,
        Self::Nord,
        Self::Daylight,
    ];

    pub fn to_theme(self) -> Theme {
        match self {
            Self::VesperObsidian => Theme::custom(
                "Vesper Obsidian".to_string(),
                iced::theme::Palette {
                    background: Color::from_rgb(0.051, 0.059, 0.086), // #0D0F16
                    text: Color::from_rgb(0.945, 0.955, 0.985),       // #F1F4FB
                    primary: Color::from_rgb(0.267, 0.878, 0.749),    // #44E0BF
                    success: Color::from_rgb(0.204, 0.827, 0.600),    // #34D399
                    danger: Color::from_rgb(0.957, 0.349, 0.431),     // #F4596E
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
            Self::VesperObsidian => f.write_str("Vesper Obsidian"),
            Self::TokyoNight => f.write_str("Tokyo Night"),
            Self::CatppuccinMocha => f.write_str("Catppuccin Mocha"),
            Self::Nord => f.write_str("Nord"),
            Self::Daylight => f.write_str("Daylight (Light)"),
        }
    }
}

/// Tonal surface layers computed from the active theme so dark themes have crisp layered depth.
pub fn surface_rail(theme: &Theme) -> Color {
    let ext = theme.extended_palette();
    let b = ext.background.base.color;
    if ext.is_dark {
        Color::from_rgb(
            (b.r * 0.72).max(0.022),
            (b.g * 0.74).max(0.025),
            (b.b * 0.80).max(0.038),
        )
    } else {
        Color::from_rgb(
            (b.r * 0.955).clamp(0.0, 1.0),
            (b.g * 0.960).clamp(0.0, 1.0),
            (b.b * 0.972).clamp(0.0, 1.0),
        )
    }
}

fn surface_card(theme: &Theme) -> Color {
    let ext = theme.extended_palette();
    let b = ext.background.base.color;
    if ext.is_dark {
        Color::from_rgb(
            (b.r + 0.036).min(1.0),
            (b.g + 0.041).min(1.0),
            (b.b + 0.056).min(1.0),
        )
    } else {
        Color::WHITE
    }
}

fn surface_elevated(theme: &Theme) -> Color {
    let ext = theme.extended_palette();
    let b = ext.background.base.color;
    if ext.is_dark {
        Color::from_rgb(
            (b.r + 0.064).min(1.0),
            (b.g + 0.072).min(1.0),
            (b.b + 0.096).min(1.0),
        )
    } else {
        ext.background.weak.color
    }
}

pub fn accent_text(theme: &Theme) -> Color {
    let p = theme.palette();
    let button = mix(surface_card(theme), p.primary, 0.12);
    if contrast(p.primary, button) < 4.5 {
        mix(p.primary, p.text, 0.28)
    } else {
        p.primary
    }
}

pub fn primary_text(theme: &Theme) -> iced::widget::text::Style {
    iced::widget::text::Style {
        color: Some(accent_text(theme)),
    }
}

pub fn muted_text(theme: &Theme) -> iced::widget::text::Style {
    iced::widget::text::Style {
        color: Some(muted_text_color(theme)),
    }
}

// Opaque mixes avoid renderer-dependent alpha blending on dark surfaces.
fn mix(base: Color, tint: Color, amount: f32) -> Color {
    Color::from_rgb(
        base.r + (tint.r - base.r) * amount,
        base.g + (tint.g - base.g) * amount,
        base.b + (tint.b - base.b) * amount,
    )
}

fn contrast(a: Color, b: Color) -> f32 {
    let luminance = |color: Color| {
        let [r, g, b, _] = color.into_linear();
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let (a, b) = (luminance(a), luminance(b));
    a.max(b) / a.min(b)
}

pub fn muted_text_color(theme: &Theme) -> Color {
    let p = theme.palette();
    let secondary = mix(p.background, p.text, 0.73);
    // Some themes already use subdued text. Keep it legible on tinted cards.
    let active = mix(surface_card(theme), p.primary, 0.10);
    if contrast(secondary, active) < 4.5 {
        mix(secondary, p.text, 0.8)
    } else {
        secondary
    }
}

pub fn subtle_border(theme: &Theme) -> Color {
    let p = theme.palette();
    mix(p.background, p.text, 0.14)
}

pub const STAR: Color = Color::from_rgb(1.0, 0.81, 0.35);

pub fn search_icon() -> text_input::Icon<Font> {
    text_input::Icon {
        font: Font::with_name("Segoe MDL2 Assets"),
        code_point: '\u{e721}',
        size: Some(14.0.into()),
        spacing: 10.0,
        side: text_input::Side::Left,
    }
}

pub fn window_frame(maximized: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme: &Theme| {
        let ext = theme.extended_palette();
        let radius = if maximized { 0.0 } else { 16.0 };
        let border_color = subtle_border(theme);
        container::Style {
            background: Some(Background::Color(ext.background.base.color)),
            text_color: Some(ext.background.base.text),
            border: Border {
                color: if maximized {
                    Color::TRANSPARENT
                } else {
                    border_color
                },
                width: if maximized { 0.0 } else { 1.0 },
                radius: Radius::new(radius),
            },
            ..Default::default()
        }
    }
}

pub fn titlebar_surface(maximized: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme: &Theme| {
        let top_radius = if maximized { 0.0 } else { 15.0 };
        container::Style {
            background: Some(Background::Color(surface_rail(theme))),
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

pub fn brand_badge(theme: &Theme) -> container::Style {
    let p = theme.palette();
    let grad = gradient::Linear::new(Radians(0.85))
        .add_stop(0.0, p.primary)
        .add_stop(1.0, Color::from_rgb(0.45, 0.42, 0.98));
    container::Style {
        background: Some(Background::Gradient(iced::Gradient::Linear(grad))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.22),
            width: 1.0,
            radius: Radius::new(7.0),
        },
        ..Default::default()
    }
}

pub fn sidebar_surface(maximized: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme: &Theme| container::Style {
        background: Some(Background::Color(surface_rail(theme))),
        border: Border {
            color: subtle_border(theme),
            width: 0.0,
            radius: Radius {
                top_left: 0.0,
                top_right: 0.0,
                bottom_right: 0.0,
                bottom_left: if maximized { 0.0 } else { 15.0 },
            },
        },
        ..Default::default()
    }
}

pub fn media_card(active: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let background = if active {
            mix(surface_card(theme), theme.palette().primary, 0.10)
        } else if theme.extended_palette().is_dark {
            surface_card(theme)
        } else {
            surface_rail(theme)
        };
        container::Style {
            background: Some(background.into()),
            border: iced::border::rounded(12),
            ..Default::default()
        }
    }
}

pub fn glass_label(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Color::from_rgba(0.025, 0.035, 0.065, 0.84).into()),
        text_color: Some(Color::WHITE),
        border: iced::border::rounded(20),
        ..Default::default()
    }
}

pub fn scene_scrim(_theme: &Theme) -> container::Style {
    let grad = gradient::Linear::new(Radians(std::f32::consts::PI))
        .add_stop(0.0, Color::from_rgba(0.01, 0.02, 0.04, 0.08))
        .add_stop(1.0, Color::from_rgba(0.01, 0.02, 0.04, 0.95));
    container::Style {
        background: Some(Background::Gradient(iced::Gradient::Linear(grad))),
        text_color: Some(Color::WHITE),
        ..Default::default()
    }
}

pub fn apply_button(theme: &Theme, status: button::Status) -> button::Style {
    let p = theme.palette();
    match status {
        button::Status::Hovered | button::Status::Pressed => primary_button(theme, status),
        _ => button::Style {
            background: Some(mix(surface_card(theme), p.primary, 0.12).into()),
            text_color: accent_text(theme),
            border: iced::border::rounded(8),
            ..Default::default()
        },
    }
}

pub fn import_picker(theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let button = primary_button(
        theme,
        match status {
            pick_list::Status::Active => button::Status::Active,
            _ => button::Status::Hovered,
        },
    );
    pick_list::Style {
        text_color: button.text_color,
        placeholder_color: button.text_color,
        handle_color: button.text_color,
        background: button
            .background
            .unwrap_or_else(|| theme.palette().primary.into()),
        border: button.border,
    }
}

pub fn card(highlighted: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme: &Theme| {
        let p = theme.palette();
        let bg = if highlighted {
            surface_elevated(theme)
        } else {
            surface_card(theme)
        };
        let border_color = if highlighted {
            Color {
                a: 0.72,
                ..p.primary
            }
        } else {
            subtle_border(theme)
        };

        container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: border_color,
                width: if highlighted { 1.4 } else { 1.0 },
                radius: Radius::new(12.0),
            },
            ..Default::default()
        }
    }
}

pub fn media_placeholder(accent: Color) -> impl Fn(&Theme) -> container::Style {
    move |theme: &Theme| {
        let base = surface_elevated(theme);
        let grad = gradient::Linear::new(Radians(2.2))
            .add_stop(0.0, Color { a: 0.28, ..accent })
            .add_stop(0.6, base)
            .add_stop(1.0, surface_rail(theme));
        container::Style {
            background: Some(Background::Gradient(iced::Gradient::Linear(grad))),
            border: Border {
                radius: Radius {
                    top_left: 15.0,
                    top_right: 15.0,
                    bottom_right: 0.0,
                    bottom_left: 0.0,
                },
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

pub fn hud_shell(theme: &Theme) -> container::Style {
    let ext = theme.extended_palette();
    let p = theme.palette();
    let bg = Color {
        a: 0.97,
        ..ext.background.base.color
    };
    container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: Color {
                a: 0.55,
                ..p.primary
            },
            width: 1.4,
            radius: Radius::new(20.0),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.55),
            offset: Vector::new(0.0, 12.0),
            blur_radius: 24.0,
        },
        ..Default::default()
    }
}

pub enum Badge {
    Accent,
    Neutral,
    Warning,
}

pub fn badge(kind: Badge) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let color = match kind {
            Badge::Accent => accent_text(theme),
            Badge::Neutral => muted_text_color(theme),
            Badge::Warning if theme.extended_palette().is_dark => STAR,
            Badge::Warning => mix(STAR, theme.palette().text, 0.55),
        };
        container::Style {
            background: Some(mix(surface_card(theme), color, 0.10).into()),
            text_color: Some(color),
            border: iced::border::rounded(8),
            ..Default::default()
        }
    }
}

pub fn count_badge(active: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let p = theme.palette();
        container::Style {
            background: Some(
                if active {
                    mix(surface_rail(theme), p.primary, 0.22)
                } else {
                    surface_elevated(theme)
                }
                .into(),
            ),
            text_color: Some(if active {
                accent_text(theme)
            } else {
                muted_text_color(theme)
            }),
            border: iced::border::rounded(8),
            ..Default::default()
        }
    }
}

pub fn tooltip_box(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(surface_elevated(theme))),
        text_color: Some(theme.palette().text),
        border: Border {
            color: subtle_border(theme),
            width: 1.0,
            radius: Radius::new(9.0),
        },
        ..Default::default()
    }
}

pub fn swatch_box(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme: &Theme| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.25),
            width: 1.0,
            radius: Radius::new(7.0),
        },
        ..Default::default()
    }
}

pub fn window_control_button(theme: &Theme, status: button::Status) -> button::Style {
    let p = theme.palette();
    let bg = match status {
        button::Status::Hovered => surface_elevated(theme),
        button::Status::Pressed => surface_card(theme),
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
            radius: Radius::new(8.0),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn window_close_button(theme: &Theme, status: button::Status) -> button::Style {
    let p = theme.palette();
    let (bg, fg) = match status {
        button::Status::Hovered => (p.danger, Color::WHITE),
        button::Status::Pressed => (
            Color {
                a: 0.78,
                ..p.danger
            },
            Color::WHITE,
        ),
        _ => (Color::TRANSPARENT, muted_text_color(theme)),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: fg,
        border: Border {
            radius: Radius::new(8.0),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn nav_button(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let p = theme.palette();
        let bg = if active {
            mix(surface_rail(theme), p.primary, 0.14)
        } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            surface_card(theme)
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(bg.into()),
            text_color: if active {
                accent_text(theme)
            } else {
                mix(p.background, p.text, 0.82)
            },
            border: iced::border::rounded(9),
            ..Default::default()
        }
    }
}

pub fn segment_chip(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let p = theme.palette();
        let (bg, text_color) = if active {
            (mix(p.background, p.primary, 0.14), accent_text(theme))
        } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            (surface_elevated(theme), p.text)
        } else {
            (Color::TRANSPARENT, muted_text_color(theme))
        };
        button::Style {
            background: Some(bg.into()),
            text_color,
            border: iced::border::rounded(8),
            ..Default::default()
        }
    }
}

pub fn glass_icon_button(theme: &Theme, status: button::Status) -> button::Style {
    let p = theme.palette();
    let bg = match status {
        button::Status::Hovered => Color::from_rgba(0.08, 0.10, 0.16, 0.92),
        button::Status::Pressed => Color::from_rgba(0.12, 0.15, 0.22, 0.95),
        _ => Color::from_rgba(0.035, 0.042, 0.068, 0.76),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: p.text,
        border: Border {
            color: Color::TRANSPARENT,
            width: 1.0,
            radius: Radius::new(999.0),
        },
        ..Default::default()
    }
}

pub fn primary_button(theme: &Theme, status: button::Status) -> button::Style {
    let ext = theme.extended_palette();
    let (bg, text_color) = match status {
        button::Status::Hovered => (ext.primary.strong.color, ext.primary.strong.text),
        button::Status::Pressed => (ext.primary.weak.color, ext.primary.weak.text),
        button::Status::Disabled => (
            Color {
                a: 0.32,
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
            radius: Radius::new(8.0),
        },
        ..Default::default()
    }
}

pub fn subtle_button(theme: &Theme, status: button::Status) -> button::Style {
    let p = theme.palette();
    let bg = match status {
        button::Status::Hovered => surface_elevated(theme),
        button::Status::Pressed => surface_rail(theme),
        _ => surface_card(theme),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: p.text,
        border: Border {
            color: subtle_border(theme),
            width: 1.0,
            radius: Radius::new(8.0),
        },
        ..Default::default()
    }
}

pub fn danger_subtle_button(theme: &Theme, status: button::Status) -> button::Style {
    let p = theme.palette();
    let bg = match status {
        button::Status::Hovered => Color {
            a: 0.22,
            ..p.danger
        },
        button::Status::Pressed => Color {
            a: 0.30,
            ..p.danger
        },
        _ => Color {
            a: 0.10,
            ..p.danger
        },
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: p.danger,
        border: Border {
            color: Color {
                a: 0.34,
                ..p.danger
            },
            width: 1.0,
            radius: Radius::new(8.0),
        },
        ..Default::default()
    }
}

pub fn hud_row_button(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme: &Theme, status| {
        let p = theme.palette();
        let bg = if selected {
            mix(p.background, p.primary, 0.14)
        } else if matches!(status, button::Status::Hovered) {
            surface_card(theme)
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: p.text,
            border: Border {
                color: if selected {
                    mix(p.background, p.primary, 0.45)
                } else {
                    Color::TRANSPARENT
                },
                width: 1.0,
                radius: Radius::new(9.0),
            },
            ..Default::default()
        }
    }
}

pub fn search_input(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let p = theme.palette();
    let border_color = match status {
        text_input::Status::Focused => p.primary,
        text_input::Status::Hovered => Color {
            a: 0.45,
            ..p.primary
        },
        _ => subtle_border(theme),
    };
    text_input::Style {
        background: Background::Color(surface_card(theme)),
        border: Border {
            color: border_color,
            width: 1.2,
            radius: Radius::new(9.0),
        },
        icon: muted_text_color(theme),
        placeholder: muted_text_color(theme),
        value: p.text,
        selection: Color {
            a: 0.35,
            ..p.primary
        },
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
                Background::Color(surface_elevated(theme)),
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
            surface_elevated(theme)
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

pub fn menu(theme: &Theme) -> iced::overlay::menu::Style {
    let palette = theme.palette();
    iced::overlay::menu::Style {
        background: surface_card(theme).into(),
        text_color: palette.text,
        selected_text_color: accent_text(theme),
        selected_background: mix(surface_card(theme), palette.primary, 0.14).into(),
        border: Border {
            color: subtle_border(theme),
            width: 1.,
            radius: 8.into(),
        },
    }
}

pub fn clean_pick_list(theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let p = theme.palette();
    let border_color = match status {
        pick_list::Status::Opened | pick_list::Status::Hovered => p.primary,
        pick_list::Status::Active => subtle_border(theme),
    };
    pick_list::Style {
        text_color: p.text,
        placeholder_color: muted_text_color(theme),
        handle_color: muted_text_color(theme),
        background: Background::Color(surface_card(theme)),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: Radius::new(8.0),
        },
    }
}

pub fn clean_progress_bar(theme: &Theme) -> progress_bar::Style {
    let p = theme.palette();
    progress_bar::Style {
        background: Background::Color(surface_elevated(theme)),
        bar: Background::Color(p.primary),
        border: Border {
            radius: Radius::new(999.0),
            ..Default::default()
        },
    }
}

pub fn vertical_scroll() -> scrollable::Direction {
    scrollable::Direction::Vertical(scrollable::Scrollbar::new().width(5).scroller_width(5))
}

pub fn thin_scrollable(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let mut base = scrollable::default(theme, status);
    base.vertical_rail.background = None;
    base.vertical_rail.scroller.border = iced::border::rounded(6);
    if matches!(status, scrollable::Status::Active) {
        base.vertical_rail.scroller.color =
            mix(theme.palette().background, theme.palette().text, 0.23);
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_labels_remain_legible_in_every_theme() {
        for choice in AppThemeChoice::ALL {
            let theme = choice.to_theme();
            for active in [false, true] {
                let Some(Background::Color(bg)) = media_card(active)(&theme).background else {
                    panic!("Expected a solid card background");
                };
                assert!(
                    contrast(muted_text_color(&theme), bg) >= 4.5,
                    "{choice} subtitle"
                );
            }
            let apply = apply_button(&theme, button::Status::Active);
            let Some(Background::Color(bg)) = apply.background else {
                panic!("Expected a solid button background");
            };
            assert!(contrast(apply.text_color, bg) >= 4.5, "{choice} action");
        }
    }
}
