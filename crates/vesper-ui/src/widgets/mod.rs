pub mod icons;
pub mod monitor_map;
pub mod preview_canvas;

pub use icons::{IconColor, IconKind, icon};
pub use monitor_map::MonitorMapCanvas;
pub use preview_canvas::{preview, rounded_top};

/// Iced 0.13 can wrap at word boundaries even with Wrapping::None.
/// Measure with the same font as the label and leave space for the ellipsis.
pub fn single_line<'a>(
    value: impl Into<std::borrow::Cow<'a, str>>,
    size: f32,
    font: iced::Font,
    muted: bool,
) -> iced::Element<'a, crate::app::Message> {
    use iced::advanced::{
        graphics,
        text::{Paragraph, Shaping, Wrapping},
    };
    use iced::widget::{container, responsive, text};
    use iced::{Length, Point, Size, alignment};

    let value = value.into();
    container(responsive(move |bounds| {
        let mut label = value.clone();
        if value.len() as f32 * size > bounds.width {
            let line = graphics::text::Paragraph::with_text(iced::advanced::Text {
                content: &value,
                bounds: Size::new(f32::MAX, bounds.height),
                size: size.into(),
                line_height: Default::default(),
                font,
                horizontal_alignment: alignment::Horizontal::Left,
                vertical_alignment: alignment::Vertical::Top,
                shaping: Shaping::Advanced,
                wrapping: Wrapping::None,
            });
            if line.min_bounds().width > bounds.width {
                let cut = line
                    .hit_test(Point::new((bounds.width - size * 1.5).max(0.0), size / 2.0))
                    .map(|hit| hit.cursor())
                    .unwrap_or(0);
                let prefix = value.get(..cut).unwrap_or_default().trim_end();
                label = format!("{prefix}…").into();
            }
        }
        let line = text(label).font(font).size(size).shaping(Shaping::Advanced);
        if muted {
            line.style(crate::style::muted_text)
        } else {
            line
        }
        .into()
    }))
    .width(Length::Fill)
    .height((size * 1.3).ceil())
    .clip(true)
    .into()
}
