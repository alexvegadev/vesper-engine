use std::collections::HashMap;

use iced::widget::{
    Column, Row, Space, button, canvas, column, container, image as iced_image, responsive, row,
    scrollable, stack, text, text_input, tooltip,
};
use iced::{Alignment, Color, ContentFit, Element, Length, Padding};
use vesper_protocol::{DaemonStatus, TargetMonitor};

use crate::app::Message;
use crate::library::{LibraryFilter, LibraryItem, LocalLibrary};
use crate::style;
use crate::widgets::{IconColor, IconKind, PreviewArtwork, PreviewBanner, icon};

#[allow(clippy::too_many_arguments)]
pub fn view<'a>(
    library: &'a LocalLibrary,
    status: Option<&'a DaemonStatus>,
    preview_caches: &'a HashMap<String, canvas::Cache>,
    local_thumbs: &'a HashMap<String, iced_image::Handle>,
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

    let items = library.filtered(effective_filter, search_query, false);

    let add_video_btn = tooltip(
        button(text("+ Video").size(12).font(style::font_semibold()))
            .padding(Padding::from([8, 14]))
            .style(style::primary_button)
            .on_press(Message::PickVideoFile),
        container(text("Import local MP4, WebM, MKV, or MOV videos").size(11))
            .padding(Padding::from([5, 9]))
            .style(style::tooltip_box),
        tooltip::Position::Bottom,
    );

    let add_web_btn = tooltip(
        button(text("+ Web").size(12).font(style::font_medium()))
            .padding(Padding::from([8, 13]))
            .style(style::subtle_button)
            .on_press(Message::PickWebFile),
        container(text("Import an interactive local HTML / WebGL wallpaper").size(11))
            .padding(Padding::from([5, 9]))
            .style(style::tooltip_box),
        tooltip::Position::Bottom,
    );

    let scan_folder_btn = tooltip(
        button(text("Scan Folder").size(12).font(style::font_medium()))
            .padding(Padding::from([8, 13]))
            .style(style::subtle_button)
            .on_press(Message::PickVideoFolder),
        container(text("Scan a directory and import all video wallpapers").size(11))
            .padding(Padding::from([5, 9]))
            .style(style::tooltip_box),
        tooltip::Position::Bottom,
    );

    let hero = row![
        column![
            text(if favorites_only { "Favorites" } else { "Library" })
                .size(22)
                .font(style::font_bold()),
            text(if favorites_only {
                "Your pinned shaders, live videos, and downloaded artwork"
            } else {
                "Local shaders, hardware-decoded videos, interactive web scenes, and downloaded packages"
            })
            .size(12)
            .style(style::muted_text),
        ]
        .spacing(2),
        Space::with_width(Length::Fill),
        row![add_video_btn, add_web_btn, scan_folder_btn]
            .spacing(8)
            .align_y(Alignment::Center),
    ]
    .align_y(Alignment::Center);

    let search = text_input("Filter library by name, shader, or filename...", search_query)
        .id(text_input::Id::new("vesper-library-search"))
        .on_input(Message::SearchChanged)
        .padding(Padding::from([10, 14]))
        .size(13)
        .style(style::search_input)
        .width(Length::Fill);

    let filter_bar: Element<'a, Message> = if favorites_only {
        row![
            container(
                text(format!("{} starred", items.len()))
                    .size(11)
                    .font(style::font_medium())
                    .style(style::muted_text)
            )
            .padding(Padding::from([5, 10]))
            .style(style::count_badge(false)),
            Space::with_width(Length::Fill),
            view_target_monitor_chips(status, selected_target),
        ]
        .align_y(Alignment::Center)
        .into()
    } else {
        let chip = |label: &'static str, f: LibraryFilter| {
            button(
                text(label).size(12).font(if filter == f {
                    style::font_semibold()
                } else {
                    style::font_medium()
                }),
            )
            .padding(Padding::from([6, 13]))
            .style(style::segment_chip(filter == f))
            .on_press(Message::FilterChanged(f))
        };

        row![
            chip("All", LibraryFilter::All),
            chip("Shaders", LibraryFilter::Shaders),
            chip("Videos", LibraryFilter::Videos),
            chip("Images", LibraryFilter::Images),
            chip("Web", LibraryFilter::Web),
            Space::with_width(Length::Fill),
            view_target_monitor_chips(status, selected_target),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    };

    let toolbar = column![hero, search, filter_bar].spacing(12);

    let body: Element<'a, Message> = if items.is_empty() {
        container(
            column![
                text(if favorites_only {
                    "No Favorites Yet"
                } else {
                    "No Matching Wallpapers"
                })
                .size(17)
                .font(style::font_semibold()),
                text(if favorites_only {
                    "Click the star icon on any wallpaper card to pin it here."
                } else {
                    "Import local videos/HTML scenes or grab live wallpapers from Discover."
                })
                .size(12)
                .style(style::muted_text),
            ]
            .spacing(6)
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

            let mut grid = Column::new().spacing(16).width(Length::Fill);
            for chunk in items.chunks(cols) {
                let mut r = Row::new().spacing(16).width(Length::Fill);
                for item in chunk {
                    r = r.push(view_card(item, status, preview_caches, local_thumbs));
                }
                for _ in chunk.len()..cols {
                    r = r.push(Space::with_width(Length::Fill));
                }
                grid = grid.push(r);
            }

            scrollable(grid.padding(Padding {
                top: 2.0,
                right: 10.0,
                bottom: 24.0,
                left: 0.0,
            }))
            .style(style::thin_scrollable)
            .height(Length::Fill)
            .into()
        })
        .into()
    };

    column![toolbar, body]
        .spacing(16)
        .height(Length::Fill)
        .into()
}

fn view_target_monitor_chips<'a>(
    status: Option<&'a DaemonStatus>,
    selected_target: &'a TargetMonitor,
) -> Element<'a, Message> {
    let mut r = row![text("Target").size(11).font(style::font_medium()).style(style::muted_text)]
        .spacing(6)
        .align_y(Alignment::Center);

    r = r.push(
        button(text("All").size(11).font(style::font_medium()))
            .padding(Padding::from([5, 10]))
            .style(style::segment_chip(*selected_target == TargetMonitor::All))
            .on_press(Message::SelectTargetMonitor(TargetMonitor::All)),
    );

    if let Some(s) = status {
        for (idx, m) in s.monitors.iter().enumerate() {
            let target = TargetMonitor::Id(m.id.clone());
            let active = *selected_target == target;
            let label = if m.is_primary {
                format!("Display {} (Primary)", idx + 1)
            } else {
                format!("Display {}", idx + 1)
            };
            r = r.push(
                button(text(label).size(11).font(style::font_medium()))
                    .padding(Padding::from([5, 10]))
                    .style(style::segment_chip(active))
                    .on_press(Message::SelectTargetMonitor(target)),
            );
        }
    }

    r.into()
}

fn truncate_chars(s: &str, max: usize) -> String {
    let mut chars = s.chars();
    let taken: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{taken}...")
    } else {
        taken
    }
}

fn view_card<'a>(
    item: &'a LibraryItem,
    status: Option<&'a DaemonStatus>,
    preview_caches: &'a HashMap<String, canvas::Cache>,
    local_thumbs: &'a HashMap<String, iced_image::Handle>,
) -> Element<'a, Message> {
    const PREVIEW_H: f32 = 158.0;

    let is_active = status
        .is_some_and(|s| s.assignments.iter().any(|a| a.source == item.source));

    let media_surface: Element<'a, Message> = if let Some(handle) = local_thumbs.get(&item.id) {
        container(
            iced_image(handle.clone())
                .content_fit(ContentFit::Cover)
                .width(Length::Fill)
                .height(Length::Fixed(PREVIEW_H)),
        )
        .width(Length::Fill)
        .height(Length::Fixed(PREVIEW_H))
        .clip(true)
        .into()
    } else if let Some(cache) = preview_caches.get(&item.id) {
        let artwork = PreviewArtwork::from_source(&item.source, item.accent_rgb);
        canvas(PreviewBanner::new(artwork, is_active, cache))
            .width(Length::Fill)
            .height(Length::Fixed(PREVIEW_H))
            .into()
    } else {
        Space::new(Length::Fill, Length::Fixed(PREVIEW_H)).into()
    };

    let badge_color = if item.is_video() {
        Color::from_rgb(0.64, 0.48, 1.0)
    } else if item.is_web() {
        Color::from_rgb(0.28, 0.72, 0.99)
    } else if item.is_image() {
        Color::from_rgb(0.96, 0.68, 0.24)
    } else {
        Color::from_rgb(0.16, 0.88, 0.70)
    };

    let top_badges = row![
        container(
            text(item.kind_badge())
                .size(10)
                .font(style::font_bold())
                .color(badge_color)
        )
        .padding(Padding::from([3, 9]))
        .style(style::glass_pill(badge_color)),
        Space::with_width(Length::Fill),
        button(icon(
            if item.favorite {
                IconKind::StarFilled
            } else {
                IconKind::StarOutline
            },
            14.0,
            if item.favorite {
                IconColor::Custom(Color::from_rgb(0.98, 0.78, 0.28))
            } else {
                IconColor::Custom(Color::from_rgba(1.0, 1.0, 1.0, 0.85))
            },
        ))
        .padding(Padding::from([6, 8]))
        .style(style::glass_icon_button)
        .on_press(Message::ToggleFavorite(item.id.clone())),
    ]
    .padding(10)
    .align_y(Alignment::Center);

    let bottom_overlay = row![
        if is_active {
            let active_col = Color::from_rgb(0.20, 0.94, 0.76);
            container(
                row![
                    icon(IconKind::Dot, 8.0, IconColor::Custom(active_col)),
                    text("ACTIVE")
                        .size(10)
                        .font(style::font_bold())
                        .color(active_col),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding(Padding::from([4, 9]))
            .style(style::glass_pill(Color::from_rgb(0.16, 0.88, 0.70)))
        } else {
            container(Space::new(0, 0))
        },
        Space::with_width(Length::Fill),
    ]
    .padding(10);

    let preview_layer = stack![
        media_surface,
        column![top_badges, Space::with_height(Length::Fill), bottom_overlay]
            .height(Length::Fixed(PREVIEW_H)),
    ];

    let mut actions = row![].spacing(8).align_y(Alignment::Center);
    if !item.builtin {
        actions = actions.push(
            button(text("Remove").size(11).font(style::font_medium()))
                .padding(Padding::from([6, 10]))
                .style(style::danger_subtle_button)
                .on_press(Message::RemoveItem(item.id.clone())),
        );
    }
    actions = actions.push(Space::with_width(Length::Fill));
    actions = actions.push(
        button(
            text(if is_active { "Re-Apply" } else { "Apply" })
                .size(12)
                .font(style::font_semibold()),
        )
        .padding(Padding::from([7, 16]))
        .style(style::primary_button)
        .on_press(Message::ApplyItem(item.id.clone())),
    );

    let details = column![
        text(truncate_chars(&item.title, 36))
            .size(14)
            .font(style::font_semibold()),
        text(truncate_chars(&item.subtitle, 54))
            .size(11)
            .style(style::muted_text),
        Space::with_height(6),
        actions,
    ]
    .spacing(3)
    .padding(Padding::from([12, 14]));

    container(column![preview_layer, details])
        .width(Length::Fill)
        .clip(true)
        .style(style::card(is_active))
        .into()
}
