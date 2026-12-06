use iced::widget::{Column, Space, button, canvas, column, container, row, scrollable, text};
use iced::{Alignment, Color, Element, Length, Padding};
use vesper_protocol::{DaemonStatus, TargetMonitor};

use crate::app::Message;
use crate::style;
use crate::widgets::MonitorMapCanvas;

pub fn view<'a>(
    status: Option<&'a DaemonStatus>,
    selected_target: &'a TargetMonitor,
) -> Element<'a, Message> {
    let Some(s) = status else {
        return container(
            column![
                text("Daemon Offline").size(18),
                text("Start vesper-daemon to inspect your displays and Explorer desktop topology.")
                    .size(13)
                    .style(|t| iced::widget::text::Style {
                        color: Some(style::muted_text_color(t)),
                    }),
                Space::with_height(8),
                button(text("Start Daemon").size(13))
                    .padding(Padding::from([9, 18]))
                    .style(style::primary_button)
                    .on_press(Message::StartDaemon),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(48)
        .center_x(Length::Fill)
        .into();
    };

    let map_header = row![
        column![
            text("Display Topology").size(16),
            text(format!(
                "{} · {} · Click a monitor to target it",
                s.topology, s.os_version
            ))
            .size(12)
            .style(|t| iced::widget::text::Style {
                color: Some(style::muted_text_color(t)),
            }),
        ]
        .spacing(2),
        Space::with_width(Length::Fill),
        button(text("Target All Monitors").size(12))
            .padding(Padding::from([7, 13]))
            .style(style::nav_button(*selected_target == TargetMonitor::All))
            .on_press(Message::SelectTargetMonitor(TargetMonitor::All)),
    ]
    .align_y(Alignment::Center);

    let map_card = container(
        column![
            map_header,
            canvas(MonitorMapCanvas::new(
                &s.monitors,
                selected_target,
                Message::SelectTargetMonitor,
            ))
            .width(Length::Fill)
            .height(Length::Fixed(190.0)),
        ]
        .spacing(10),
    )
    .padding(16)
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
            Color::from_rgb(0.16, 0.85, 0.69)
        } else {
            Color::from_rgb(0.55, 0.42, 0.96)
        };

        let card = container(
            row![
                column![
                    row![
                        text(format!("Display {}  ({})", idx + 1, m.id)).size(15),
                        container(
                            text(if m.is_primary { "PRIMARY" } else { "SECONDARY" })
                                .size(10)
                                .color(role_color)
                        )
                        .padding(Padding::from([2, 8]))
                        .style(style::pill(role_color)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    text(format!(
                        "Resolution {}×{} · Position ({}, {}) · DPI {}×{} ({}%)",
                        m.bounds.width,
                        m.bounds.height,
                        m.bounds.x,
                        m.bounds.y,
                        m.dpi_x,
                        m.dpi_y,
                        m.scale_percent
                    ))
                    .size(12)
                    .style(|t| iced::widget::text::Style {
                        color: Some(style::muted_text_color(t)),
                    }),
                    text(format!("Active Wallpaper: {assigned}"))
                        .size(12)
                        .style(style::primary_text),
                ]
                .spacing(5)
                .width(Length::Fill),
                button(
                    text(if is_selected {
                        "Targeted ✓"
                    } else {
                        "Target Monitor"
                    })
                    .size(12)
                )
                .padding(Padding::from([8, 14]))
                .style(if is_selected {
                    style::primary_button
                } else {
                    style::subtle_button
                })
                .on_press(Message::SelectTargetMonitor(target)),
            ]
            .align_y(Alignment::Center),
        )
        .padding(16)
        .width(Length::Fill)
        .style(style::card(is_selected));

        cards = cards.push(card);
    }

    scrollable(
        column![map_card, cards]
            .spacing(14)
            .padding(Padding {
                top: 2.0,
                right: 10.0,
                bottom: 20.0,
                left: 0.0,
            }),
    )
    .style(style::thin_scrollable)
    .height(Length::Fill)
    .into()
}
