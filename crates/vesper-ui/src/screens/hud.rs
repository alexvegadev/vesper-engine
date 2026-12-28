use std::collections::HashMap;

use iced::widget::{
    Column, Space, button, column, container, image as iced_image, row, scrollable, text,
    text_input,
};
use iced::{Alignment, Element, Length, Padding};
use vesper_protocol::MonitorId;

use crate::app::{Message, hud_input_id};
use crate::library::LibraryItem;
use crate::style;
use crate::widgets::{IconColor, IconKind, icon, preview};

const LIST_ID: &str = "vesper-switcher-list";

/// Keep the selection visible through keyboard navigation and wraparound.
pub fn reveal(index: usize, count: usize) -> iced::Task<Message> {
    let y = index as f32 / count.saturating_sub(1).max(1) as f32;
    scrollable::snap_to(
        scrollable::Id::new(LIST_ID),
        scrollable::RelativeOffset { x: 0., y },
    )
}

pub fn view<'a>(
    items: &[&'a LibraryItem],
    local_thumbs: &'a HashMap<String, iced_image::Handle>,
    query: &'a str,
    selected_idx: usize,
    cursor_monitor: Option<&'a MonitorId>,
    target_all: bool,
) -> Element<'a, Message> {
    let target_label = if target_all {
        "All displays".to_string()
    } else if let Some(mon) = cursor_monitor {
        mon.to_string()
    } else {
        "All displays".to_string()
    };

    let header = row![
        container(Space::new(8, 8)).style(style::brand_badge),
        text("Quick Switcher")
            .size(17)
            .font(style::font_bold())
            .style(style::primary_text),
        Space::with_width(Length::Fill),
        button(text(target_label).size(11).font(style::font_medium()))
            .padding(Padding::from([4, 10]))
            .style(style::segment_chip(target_all))
            .on_press(Message::HudToggleTargetScope),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let search = text_input("Search wallpapers", query)
        .id(hud_input_id())
        .icon(style::search_icon())
        .on_input(Message::HudQueryChanged)
        .on_submit(Message::HudApplySelected)
        .padding(Padding::from([12, 14]))
        .size(15)
        .style(style::search_input);

    let mut list = Column::new().spacing(6);
    if items.is_empty() {
        list = list.push(
            container(
                text("No matching wallpapers found")
                    .size(13)
                    .style(style::muted_text),
            )
            .padding(28)
            .center_x(Length::Fill),
        );
    } else {
        for (idx, item) in items.iter().enumerate() {
            let selected = idx == selected_idx;
            let thumb = preview(item, local_thumbs.get(&item.id), Length::Fixed(76.0), 43.0);

            let row_content = row![
                thumb,
                column![
                    row![
                        crate::widgets::single_line(
                            item.title.as_str(),
                            14.,
                            style::font_semibold(),
                            false
                        ),
                        if item.favorite {
                            icon(IconKind::StarFilled, 12.0, IconColor::Custom(style::STAR))
                        } else {
                            Space::new(0, 0).into()
                        },
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                    text(item.kind_badge()).size(12).style(style::muted_text),
                ]
                .spacing(2)
                .width(Length::Fill),
                text(if selected { "Enter to apply" } else { "" })
                    .size(11)
                    .font(style::font_semibold())
                    .style(style::primary_text),
            ]
            .spacing(12)
            .align_y(Alignment::Center);

            list = list.push(
                button(row_content)
                    .width(Length::Fill)
                    .padding(Padding::from([7, 10]))
                    .style(style::hud_row_button(selected))
                    .on_press(Message::HudSelectIndex(idx)),
            );
        }
    }

    let footer = row![
        text("↑ ↓   Navigate       Enter   Apply       Tab   Display       Esc   Close")
            .size(11)
            .style(style::muted_text),
        Space::with_width(Length::Fill),
        button(text("Open Library").size(11).font(style::font_medium()))
            .padding(Padding::from([5, 12]))
            .style(style::subtle_button)
            .on_press(Message::OpenMainWindow),
    ]
    .align_y(Alignment::Center);

    container(
        column![
            header,
            search,
            scrollable(list.padding(Padding::ZERO.right(10)))
                .id(scrollable::Id::new(LIST_ID))
                .style(style::thin_scrollable)
                .height(Length::Fill),
            footer,
        ]
        .spacing(12)
        .padding(18),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(style::hud_shell)
    .into()
}
