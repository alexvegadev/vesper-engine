use iced::widget::{
    Column, Row, Space, button, container, row, scrollable, text, text_input, tooltip,
};
use iced::{Alignment, Element, Length, Padding, Size};

use crate::app::Message;
use crate::style;
use crate::widgets::{IconColor, IconKind, icon, single_line};

const GAP: f32 = 16.0;
const SCROLL_GUTTER: f32 = 10.0;
const MIN_TILE: f32 = 288.0;
const DETAILS_HEIGHT: f32 = 64.0;

/// Fit two complete rows when possible without squeezing the artwork into strips.
fn dimensions(size: Size) -> (usize, f32) {
    let available = size.width - SCROLL_GUTTER;
    let cols = (((available + GAP) / (MIN_TILE + GAP)) as usize).clamp(1, 6);
    let tile_width = (available - GAP * (cols - 1) as f32) / cols as f32;
    let half_page = (size.height - GAP) * 0.5 - DETAILS_HEIGHT;
    let height = (tile_width * 9.0 / 16.0).min(half_page).clamp(116.0, 260.0);
    (cols, height.floor())
}

pub fn grid<'a>(
    count: usize,
    bounds: Size,
    card: impl Fn(usize, f32) -> Element<'a, Message>,
) -> Column<'a, Message> {
    let (cols, height) = dimensions(bounds);
    let mut grid = Column::new().spacing(GAP).width(Length::Fill);
    for first in (0..count).step_by(cols) {
        let len = (count - first).min(cols);
        let mut row = Row::new().spacing(GAP).width(Length::Fill);
        for item in first..first + len {
            row = row.push(card(item, height));
        }
        for _ in len..cols {
            row = row.push(Space::with_width(Length::Fill));
        }
        grid = grid.push(row);
    }
    grid
}

pub fn scroll<'a>(grid: Column<'a, Message>) -> Element<'a, Message> {
    scrollable(grid.padding(Padding::ZERO.right(SCROLL_GUTTER)))
        .direction(style::vertical_scroll())
        .style(style::thin_scrollable)
        .height(Length::Fill)
        .into()
}

pub fn search<'a>(
    id: &'static str,
    hint: &str,
    query: &str,
    changed: fn(String) -> Message,
    submit: Option<Message>,
) -> Element<'a, Message> {
    let input = text_input(hint, query)
        .id(text_input::Id::new(id))
        .icon(style::search_icon())
        .padding([9, 12])
        .size(13)
        .style(style::search_input)
        .on_input(changed)
        .on_submit_maybe(submit);
    let mut field = row![input].align_y(Alignment::Center);
    if !query.is_empty() {
        field = field.push(
            button(icon(IconKind::Close, 12.0, IconColor::Muted))
                .padding(10)
                .style(style::window_control_button)
                .on_press(changed(String::new())),
        );
    }
    field.into()
}

pub fn details<'a>(
    title: &'a str,
    subtitle: impl Into<std::borrow::Cow<'a, str>>,
    hint: &'a str,
    actions: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let labels = iced::widget::column![
        single_line(title, 15., style::font_semibold(), false),
        single_line(subtitle, 12., style::UI_FONT, true),
    ]
    .spacing(2)
    .width(Length::Fill);
    let labels = tooltip(
        container(labels).clip(true).width(Length::Fill),
        container(
            iced::widget::column![
                text(title).size(13).font(style::font_semibold()),
                text(hint).size(12).style(style::muted_text),
            ]
            .spacing(4),
        )
        .max_width(340)
        .padding(10)
        .style(style::tooltip_box),
        tooltip::Position::Top,
    );
    row![labels, actions.into()]
        .align_y(Alignment::Center)
        .spacing(10)
        .padding([0, 14])
        .height(DETAILS_HEIGHT)
        .width(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_scales_with_the_viewport() {
        for (width, height, expected) in [
            (280., 400., 1),
            (570., 400., 1),
            (610., 386., 2),
            (890., 536., 2),
            (1140., 640., 3),
            (1290., 800., 4),
            (2500., 1200., 6),
        ] {
            let (cols, preview) = dimensions(Size::new(width, height));
            assert_eq!(cols, expected);
            assert!((116.0..=260.0).contains(&preview));
            assert!(2.0 * (preview + DETAILS_HEIGHT) + GAP <= height);
        }
    }
}
