use std::collections::HashMap;

use iced::widget::{
    Column, Space, button, canvas, column, container, image as iced_image, row, scrollable, text,
    text_input,
};
use iced::{Alignment, Color, ContentFit, Element, Length, Padding};
use vesper_protocol::MonitorId;

use crate::app::{Message, hud_input_id};
use crate::library::LibraryItem;
use crate::style;
use crate::widgets::{IconColor, IconKind, PreviewArtwork, PreviewBanner, icon};

pub fn view<'a>(
    items: &[&'a LibraryItem],
    preview_caches: &'a HashMap<String, canvas::Cache>,
    local_thumbs: &'a HashMap<String, iced_image::Handle>,
    query: &'a str,
    selected_idx: usize,
    cursor_monitor: Option<&'a MonitorId>,
    target_all: bool,
) -> Element<'a, Message> {
    let target_label = if target_all {
        "All Displays (Tab)".to_string()
    } else if let Some(mon) = cursor_monitor {
        format!("{mon} (Tab)")
    } else {
        "All Displays (Tab)".to_string()
    };

    let header = row![
        container(Space::new(8, 8)).style(style::brand_badge),
        text("QUICK SWITCHER")
            .size(11)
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

    let search = text_input("Type to switch wallpaper instantly...", query)
        .id(hud_input_id())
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
            let thumb: Element<'a, Message> = if let Some(handle) = local_thumbs.get(&item.id) {
                container(
                    iced_image(handle.clone())
                        .content_fit(ContentFit::Cover)
                        .width(Length::Fixed(72.0))
                        .height(Length::Fixed(42.0)),
                )
                .width(Length::Fixed(72.0))
                .height(Length::Fixed(42.0))
                .clip(true)
                .into()
            } else if let Some(cache) = preview_caches.get(&item.id) {
                let artwork = PreviewArtwork::from_source(&item.source, item.accent_rgb);
                // Row selection highlight is styled on `hud_row_button`, so the preview canvas
                // stays static and never needs cache invalidation on Up/Down key presses.
                canvas(PreviewBanner::new(artwork, false, cache))
                    .width(Length::Fixed(72.0))
                    .height(Length::Fixed(42.0))
                    .into()
            } else {
                Space::new(72, 42).into()
            };

            let row_content = row![
                thumb,
                column![
                    row![
                        text(&item.title).size(14).font(style::font_semibold()),
                        if item.favorite {
                            icon(
                                IconKind::StarFilled,
                                12.0,
                                IconColor::Custom(Color::from_rgb(0.98, 0.78, 0.28)),
                            )
                        } else {
                            Space::new(0, 0).into()
                        },
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                    text(item.kind_badge()).size(10).style(style::muted_text),
                ]
                .spacing(2)
                .width(Length::Fill),
                text(if selected { "Enter to Apply" } else { "" })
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
        text("Up/Down Navigate  |  Enter Apply  |  Tab Scope  |  Esc Close")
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
            scrollable(list)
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
