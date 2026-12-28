use iced::widget::{Column, Space, button, canvas, column, container, row, scrollable, text};
use iced::{Alignment, Element, Length, Padding};
use vesper_protocol::{DaemonStatus, TargetMonitor};

use crate::app::Message;
use crate::library::LocalLibrary;
use crate::style;
use crate::widgets::{IconColor, IconKind, MonitorMapCanvas, icon};

pub fn view<'a>(
    status: Option<&'a DaemonStatus>,
    selected_target: &'a TargetMonitor,
    library: &LocalLibrary,
) -> Element<'a, Message> {
    let hero = row![
        text("Displays").size(28).font(style::font_bold()),
        Space::with_width(Length::Fill),
        button(text("All displays").size(12).font(style::font_semibold()))
            .padding(Padding::from([7, 14]))
            .style(style::segment_chip(*selected_target == TargetMonitor::All))
            .on_press(Message::SelectTargetMonitor(TargetMonitor::All)),
    ]
    .align_y(Alignment::Center)
    .height(38)
    .padding(Padding::ZERO.right(10));

    let Some(s) = status else {
        return column![
            hero,
            container(
                column![
                    text("Displays unavailable")
                        .size(17)
                        .font(style::font_semibold()),
                    text("Start the daemon to view your connected displays.")
                        .size(12)
                        .style(style::muted_text),
                    Space::with_height(8),
                    button(text("Start daemon").size(13).font(style::font_semibold()))
                        .padding(Padding::from([9, 20]))
                        .style(style::primary_button)
                        .on_press(Message::StartDaemon),
                ]
                .spacing(6)
                .align_x(Alignment::Center),
            )
            .center(Length::Fill)
        ]
        .spacing(16)
        .height(Length::Fill)
        .into();
    };

    let map_card = container(
        column![
            row![
                text("Select a display to apply wallpapers to")
                    .size(15)
                    .font(style::font_semibold()),
                Space::with_width(Length::Fill),
                text(&s.os_version).size(11).style(style::muted_text),
            ]
            .align_y(Alignment::Center),
            canvas(MonitorMapCanvas::new(
                &s.monitors,
                selected_target,
                Message::SelectTargetMonitor,
            ))
            .width(Length::Fill)
            .height(Length::Fixed(160.0)),
        ]
        .spacing(12),
    )
    .padding(18)
    .width(Length::Fill)
    .style(style::card(false));

    let mut cards = Column::new().spacing(12);
    for (idx, m) in s.monitors.iter().enumerate() {
        let assigned = s
            .assignments
            .iter()
            .find(|a| a.monitor_id == m.id)
            .map(|a| {
                let title = library
                    .items
                    .iter()
                    .find(|item| item.matches_source(&a.source))
                    .map(|item| item.title.clone())
                    .unwrap_or_else(|| a.source.label());
                format!("{title}  ·  {}", a.backend)
            })
            .unwrap_or_else(|| "No wallpaper".into());

        let target = TargetMonitor::Id(m.id.clone());
        let is_selected = *selected_target == target;

        let card = container(
            row![
                column![
                    row![
                        text(format!("Display {}", idx + 1))
                            .size(15)
                            .font(style::font_semibold()),
                        text(if m.is_primary { "Primary" } else { "Secondary" })
                            .size(12)
                            .font(style::font_semibold())
                            .style(style::primary_text),
                        text(&m.id.0)
                            .size(12)
                            .style(style::muted_text)
                            .wrapping(text::Wrapping::None),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    text(format!(
                        "{} × {}   ·   Offset ({}, {})   ·   {} × {} DPI   ·   {}%",
                        m.bounds.width,
                        m.bounds.height,
                        m.bounds.x,
                        m.bounds.y,
                        m.dpi_x,
                        m.dpi_y,
                        m.scale_percent
                    ))
                    .size(12)
                    .style(style::muted_text),
                    text(assigned)
                        .size(12)
                        .font(style::font_medium())
                        .style(style::primary_text),
                ]
                .spacing(5)
                .width(Length::Fill),
                button(if is_selected {
                    Element::from(
                        row![
                            icon(IconKind::Check, 12.0, IconColor::Primary),
                            text("Selected").size(12).font(style::font_semibold()),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                } else {
                    Element::from(text("Select display").size(12).font(style::font_semibold()))
                })
                .padding(Padding::from([8, 15]))
                .style(if is_selected {
                    style::apply_button
                } else {
                    style::subtle_button
                })
                .on_press(Message::SelectTargetMonitor(target)),
            ]
            .align_y(Alignment::Center),
        )
        .padding(18)
        .width(Length::Fill)
        .style(style::card(is_selected));

        cards = cards.push(card);
    }

    column![
        hero,
        scrollable(column![map_card, cards].spacing(14).padding(Padding {
            top: 2.0,
            right: 10.0,
            bottom: 24.0,
            left: 0.0,
        }),)
        .direction(style::vertical_scroll())
        .style(style::thin_scrollable)
        .height(Length::Fill),
    ]
    .spacing(16)
    .height(Length::Fill)
    .into()
}
