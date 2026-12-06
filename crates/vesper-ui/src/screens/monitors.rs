use iced::widget::{Column, Space, button, canvas, column, container, row, scrollable, text};
use iced::{Alignment, Color, Element, Length, Padding};
use vesper_protocol::{DaemonStatus, TargetMonitor};

use crate::app::Message;
use crate::style;
use crate::widgets::{IconColor, IconKind, MonitorMapCanvas, icon};

pub fn view<'a>(
    status: Option<&'a DaemonStatus>,
    selected_target: &'a TargetMonitor,
) -> Element<'a, Message> {
    let hero = row![
        column![
            text("Displays").size(22).font(style::font_bold()),
            text("Interactive multi-monitor layout & per-display wallpaper assignments")
                .size(12)
                .style(style::muted_text),
        ]
        .spacing(2),
        Space::with_width(Length::Fill),
        button(
            text("Target All Displays")
                .size(12)
                .font(style::font_semibold())
        )
        .padding(Padding::from([7, 14]))
        .style(style::segment_chip(*selected_target == TargetMonitor::All))
        .on_press(Message::SelectTargetMonitor(TargetMonitor::All)),
    ]
    .align_y(Alignment::Center);

    let Some(s) = status else {
        return column![
            hero,
            container(
                column![
                    text("Daemon Offline").size(17).font(style::font_semibold()),
                    text("Start vesper-daemon to inspect your displays and Explorer desktop topology.")
                        .size(12)
                        .style(style::muted_text),
                    Space::with_height(8),
                    button(text("Start Daemon").size(13).font(style::font_semibold()))
                        .padding(Padding::from([9, 20]))
                        .style(style::primary_button)
                        .on_press(Message::StartDaemon),
                ]
                .spacing(6)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .padding(56)
            .center_x(Length::Fill)
        ]
        .spacing(16)
        .height(Length::Fill)
        .into();
    };

    let map_card = container(
        column![
            row![
                text("Spatial Topology").size(15).font(style::font_semibold()),
                Space::with_width(Length::Fill),
                text(format!("{} | {}", s.topology, s.os_version))
                    .size(11)
                    .style(style::muted_text),
            ]
            .align_y(Alignment::Center),
            canvas(MonitorMapCanvas::new(
                &s.monitors,
                selected_target,
                Message::SelectTargetMonitor,
            ))
            .width(Length::Fill)
            .height(Length::Fixed(196.0)),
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
            .map(|a| format!("{}  [{}]", a.source.label(), a.backend))
            .unwrap_or_else(|| "<unassigned>".into());

        let target = TargetMonitor::Id(m.id.clone());
        let is_selected = *selected_target == target;

        let role_color = if m.is_primary {
            Color::from_rgb(0.16, 0.88, 0.70)
        } else {
            Color::from_rgb(0.58, 0.44, 0.98)
        };

        let card = container(
            row![
                column![
                    row![
                        text(format!("Display {}", idx + 1))
                            .size(15)
                            .font(style::font_semibold()),
                        text(&m.id.0).size(12).style(style::muted_text),
                        container(
                            text(if m.is_primary { "PRIMARY" } else { "SECONDARY" })
                                .size(10)
                                .font(style::font_bold())
                                .color(role_color)
                        )
                        .padding(Padding::from([2, 8]))
                        .style(style::pill(role_color)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    text(format!(
                        "{}x{} | Offset ({}, {}) | DPI {}x{} ({}%)",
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
                    text(format!("Active: {assigned}"))
                        .size(12)
                        .font(style::font_medium())
                        .style(style::primary_text),
                ]
                .spacing(5)
                .width(Length::Fill),
                button(if is_selected {
                    Element::from(
                        row![
                            icon(IconKind::Check, 12.0, IconColor::Custom(Color::from_rgb(0.04, 0.06, 0.08))),
                            text("Targeted").size(12).font(style::font_semibold()),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                } else {
                    Element::from(text("Target Display").size(12).font(style::font_semibold()))
                })
                .padding(Padding::from([8, 15]))
                .style(if is_selected {
                    style::primary_button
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
        scrollable(
            column![map_card, cards]
                .spacing(14)
                .padding(Padding {
                    top: 2.0,
                    right: 10.0,
                    bottom: 24.0,
                    left: 0.0,
                }),
        )
        .style(style::thin_scrollable)
        .height(Length::Fill),
    ]
    .spacing(16)
    .height(Length::Fill)
    .into()
}
