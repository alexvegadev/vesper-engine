use std::collections::HashMap;

use iced::widget::{
    Column, Space, button, canvas, column, container, horizontal_rule, row, scrollable, text,
    text_input,
};
use iced::{Alignment, Color, Element, Length, Padding};
use vesper_protocol::MonitorId;

use crate::app::{Message, hud_input_id};
use crate::library::LibraryItem;
use crate::style;
use crate::widgets::{PreviewArtwork, PreviewBanner};

pub fn view<'a>(
    items: &[&'a LibraryItem],
    preview_caches: &'a HashMap<String, canvas::Cache>,
    query: &'a str,
    selected_idx: usize,
    cursor_monitor: Option<&'a MonitorId>,
    target_all: bool,
) -> Element<'a, Message> {
    let target_label = if target_all {
        "Scope: All Monitors (Tab)".to_string()
    } else if let Some(mon) = cursor_monitor {
        format!("Scope: {mon} (Tab)")
    } else {
        "Scope: All Monitors (Tab)".to_string()
    };

    let header = row![
        text("VESPER QUICK SWITCHER")
            .size(12)
            .style(style::primary_text),
        Space::with_width(Length::Fill),
        button(text(target_label).size(11))
            .padding(Padding::from([4, 10]))
            .style(style::subtle_button)
            .on_press(Message::HudToggleTargetScope),
    ]
    .align_y(Alignment::Center);

    let search = text_input("Type to switch wallpaper instantly...", query)
        .id(hud_input_id())
        .on_input(Message::HudQueryChanged)
        .on_submit(Message::HudApplySelected)
        .padding(12)
        .size(15)
        .style(style::search_input);

    let mut list = Column::new().spacing(6);
    if items.is_empty() {
        list = list.push(
            container(
                text("No matching wallpapers found")
                    .size(13)
                    .style(|t| iced::widget::text::Style {
                        color: Some(style::muted_text_color(t)),
                    }),
            )
            .padding(24)
            .center_x(Length::Fill),
        );
    } else {
        for (idx, item) in items.iter().enumerate() {
            let selected = idx == selected_idx;
            let artwork = PreviewArtwork::from_source(&item.source, item.accent_rgb);
            let thumb: Element<'a, Message> = if let Some(cache) = preview_caches.get(&item.id) {
                canvas(PreviewBanner::new(artwork, selected, cache))
                    .width(Length::Fixed(64.0))
                    .height(Length::Fixed(38.0))
                    .into()
            } else {
                Space::new(64, 38).into()
            };

            let row_content = row![
                thumb,
                column![
                    row![
                        text(&item.title).size(14),
                        if item.favorite {
                            text("★").size(12).color(Color::from_rgb(0.98, 0.76, 0.28))
                        } else {
                            text("")
                        },
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                    text(item.kind_badge())
                        .size(10)
                        .style(|t| iced::widget::text::Style {
                            color: Some(style::muted_text_color(t)),
                        }),
                ]
                .spacing(2)
                .width(Length::Fill),
                text(if selected { "↵ Apply" } else { "" })
                    .size(11)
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
        text("↑↓ Navigate · ↵ Apply · Tab Scope · Esc Close")
            .size(11)
            .style(|t| iced::widget::text::Style {
                color: Some(style::muted_text_color(t)),
            }),
        Space::with_width(Length::Fill),
        button(text("Open Library").size(11))
            .padding(Padding::from([5, 11]))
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
            horizontal_rule(1),
            footer,
        ]
        .spacing(10)
        .padding(16),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(style::hud_shell)
    .into()
}
