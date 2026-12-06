use std::collections::HashMap;

use iced::widget::{
    Column, Row, Space, button, canvas, column, container, responsive, row, scrollable, stack, text,
    text_input, tooltip,
};
use iced::{Alignment, Color, Element, Length, Padding};
use vesper_protocol::{DaemonStatus, TargetMonitor};

use crate::app::Message;
use crate::library::{LibraryFilter, LibraryItem, LocalLibrary};
use crate::style;
use crate::widgets::{PreviewArtwork, PreviewBanner};

pub fn view<'a>(
    library: &'a LocalLibrary,
    status: Option<&'a DaemonStatus>,
    preview_caches: &'a HashMap<String, canvas::Cache>,
    favorites_only: bool,
    filter: LibraryFilter,
    search_query: &'a str,
    selected_target: &'a TargetMonitor,
) -> Element<'a, Message> {
    let effective_filter = if favorites_only {
        LibraryFilter::Favorites
    } else {
        filter
    };

    let search = text_input("Search wallpapers, shaders, or video filenames...", search_query)
        .id(text_input::Id::new("vesper-library-search"))
        .on_input(Message::SearchChanged)
        .padding(11)
        .size(14)
        .style(style::search_input)
        .width(Length::Fill);

    let add_video_btn = tooltip(
        button(text("+ Add Video").size(13))
            .padding(Padding::from([10, 15]))
            .style(style::primary_button)
            .on_press(Message::PickVideoFile),
        container(text("Import local MP4, WebM, MKV, or MOV videos").size(12))
            .padding(Padding::from([5, 9]))
            .style(style::tooltip_box),
        tooltip::Position::Bottom,
    );

    let scan_folder_btn = tooltip(
        button(text("Scan Folder").size(13))
            .padding(Padding::from([10, 14]))
            .style(style::subtle_button)
            .on_press(Message::PickVideoFolder),
        container(text("Scan a directory and import all video wallpapers").size(12))
            .padding(Padding::from([5, 9]))
            .style(style::tooltip_box),
        tooltip::Position::Bottom,
    );

    let add_web_btn = tooltip(
        button(text("+ Web").size(13))
            .padding(Padding::from([10, 14]))
            .style(style::subtle_button)
            .on_press(Message::PickWebFile),
        container(text("Import an interactive local HTML / WebGL wallpaper").size(12))
            .padding(Padding::from([5, 9]))
            .style(style::tooltip_box),
        tooltip::Position::Bottom,
    );

    let filter_bar: Element<'a, Message> = if favorites_only {
        row![
            text("Pinned Favorites").size(14),
            Space::with_width(Length::Fill),
            view_target_monitor_chips(status, selected_target),
        ]
        .align_y(Alignment::Center)
        .into()
    } else {
        let chip = |label: &'static str, f: LibraryFilter| {
            button(text(label).size(12))
                .padding(Padding::from([6, 13]))
                .style(style::nav_button(filter == f))
                .on_press(Message::FilterChanged(f))
        };

        row![
            chip("All", LibraryFilter::All),
            chip("Shaders", LibraryFilter::Shaders),
            chip("Videos", LibraryFilter::Videos),
            chip("Web", LibraryFilter::Web),
            Space::with_width(Length::Fill),
            view_target_monitor_chips(status, selected_target),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    };

    let toolbar = column![
        row![search, add_video_btn, add_web_btn, scan_folder_btn]
            .spacing(10)
            .align_y(Alignment::Center),
        filter_bar,
    ]
    .spacing(10);

    let items = library.filtered(effective_filter, search_query, false);

    let body: Element<'a, Message> = if items.is_empty() {
        container(
            column![
                text(if favorites_only {
                    "No favorites starred yet"
                } else {
                    "No wallpapers match your filter"
                })
                .size(18),
                text("Click the ★ on any wallpaper or import local MP4 / WebM / MKV videos.")
                    .size(13)
                    .style(|t| iced::widget::text::Style {
                        color: Some(style::muted_text_color(t)),
                    }),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(56)
        .center_x(Length::Fill)
        .into()
    } else {
        responsive(move |bounds| {
            let cols = if bounds.width >= 960.0 {
                3
            } else if bounds.width >= 560.0 {
                2
            } else {
                1
            };

            let mut grid = Column::new().spacing(14).width(Length::Fill);
            for chunk in items.chunks(cols) {
                let mut r = Row::new().spacing(14).width(Length::Fill);
                for item in chunk {
                    r = r.push(view_card(item, status, preview_caches));
                }
                for _ in chunk.len()..cols {
                    r = r.push(Space::with_width(Length::Fill));
                }
                grid = grid.push(r);
            }

            scrollable(grid.padding(Padding {
                top: 2.0,
                right: 10.0,
                bottom: 20.0,
                left: 0.0,
            }))
            .style(style::thin_scrollable)
            .height(Length::Fill)
            .into()
        })
        .into()
    };

    column![toolbar, body]
        .spacing(14)
        .height(Length::Fill)
        .into()
}

fn view_target_monitor_chips<'a>(
    status: Option<&'a DaemonStatus>,
    selected_target: &'a TargetMonitor,
) -> Element<'a, Message> {
    let mut r = row![text("Target:").size(12).style(|t| iced::widget::text::Style {
        color: Some(style::muted_text_color(t)),
    })]
    .spacing(6)
    .align_y(Alignment::Center);

    r = r.push(
        button(text("All Displays").size(12))
            .padding(Padding::from([5, 10]))
            .style(style::nav_button(*selected_target == TargetMonitor::All))
            .on_press(Message::SelectTargetMonitor(TargetMonitor::All)),
    );

    if let Some(s) = status {
        for (idx, m) in s.monitors.iter().enumerate() {
            let target = TargetMonitor::Id(m.id.clone());
            let active = *selected_target == target;
            let label = if m.is_primary {
                format!("Display {} ★", idx + 1)
            } else {
                format!("Display {}", idx + 1)
            };
            r = r.push(
                button(text(label).size(12))
                    .padding(Padding::from([5, 10]))
                    .style(style::nav_button(active))
                    .on_press(Message::SelectTargetMonitor(target)),
            );
        }
    }

    r.into()
}

fn view_card<'a>(
    item: &'a LibraryItem,
    status: Option<&'a DaemonStatus>,
    preview_caches: &'a HashMap<String, canvas::Cache>,
) -> Element<'a, Message> {
    let is_active = status
        .is_some_and(|s| s.assignments.iter().any(|a| a.source == item.source));

    let artwork = PreviewArtwork::from_source(&item.source, item.accent_rgb);
    let banner_canvas: Element<'a, Message> = if let Some(cache) = preview_caches.get(&item.id) {
        canvas(PreviewBanner::new(artwork, is_active, cache))
            .width(Length::Fill)
            .height(Length::Fixed(128.0))
            .into()
    } else {
        Space::new(Length::Fill, Length::Fixed(128.0)).into()
    };

    let badge_color = if item.is_video() {
        Color::from_rgb(0.58, 0.44, 0.98)
    } else if item.is_web() {
        Color::from_rgb(0.28, 0.66, 0.99)
    } else {
        Color::from_rgb(0.16, 0.85, 0.69)
    };

    let top_badges = row![
        container(text(item.kind_badge()).size(10).color(badge_color))
            .padding(Padding::from([3, 8]))
            .style(style::pill(badge_color)),
        Space::with_width(Length::Fill),
        button(
            text(if item.favorite { "★" } else { "☆" })
                .size(15)
                .color(if item.favorite {
                    Color::from_rgb(0.98, 0.76, 0.28)
                } else {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.78)
                })
        )
        .padding(Padding::from([3, 8]))
        .style(style::subtle_button)
        .on_press(Message::ToggleFavorite(item.id.clone())),
    ]
    .padding(10)
    .align_y(Alignment::Center);

    let bottom_overlay = row![
        if is_active {
            container(
                text("● ACTIVE")
                    .size(10)
                    .color(Color::from_rgb(0.20, 0.92, 0.74)),
            )
            .padding(Padding::from([3, 8]))
            .style(style::pill(Color::from_rgb(0.16, 0.85, 0.69)))
        } else {
            container(Space::new(0, 0))
        },
        Space::with_width(Length::Fill),
    ]
    .padding(10);

    let preview_layer = stack![
        banner_canvas,
        column![top_badges, Space::with_height(Length::Fill), bottom_overlay]
            .height(Length::Fixed(128.0)),
    ];

    let mut actions = row![].spacing(8).align_y(Alignment::Center);
    if !item.builtin {
        actions = actions.push(
            button(text("Remove").size(12))
                .padding(Padding::from([6, 10]))
                .style(style::danger_subtle_button)
                .on_press(Message::RemoveItem(item.id.clone())),
        );
    }
    actions = actions.push(Space::with_width(Length::Fill));
    actions = actions.push(
        button(text(if is_active { "Re-Apply" } else { "Apply" }).size(12))
            .padding(Padding::from([7, 16]))
            .style(style::primary_button)
            .on_press(Message::ApplyItem(item.id.clone())),
    );

    let details = column![
        text(&item.title).size(15),
        text(&item.subtitle)
            .size(11)
            .style(|t| iced::widget::text::Style {
                color: Some(style::muted_text_color(t)),
            }),
        Space::with_height(4),
        actions,
    ]
    .spacing(5)
    .padding(12);

    container(column![preview_layer, details])
        .width(Length::Fill)
        .style(style::card(is_active))
        .into()
}
