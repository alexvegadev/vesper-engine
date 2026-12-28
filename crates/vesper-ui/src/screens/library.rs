use std::collections::HashMap;
use std::fmt;

use iced::widget::{
    Space, button, column, container, image, pick_list, responsive, row, stack, text, tooltip,
};
use iced::{Alignment, Color, Element, Length};
use vesper_protocol::{DaemonStatus, TargetMonitor, WallpaperSource};

use super::gallery;
use crate::app::{Message, NavTab};
use crate::library::{LibraryFilter, LibraryItem, LocalLibrary};
use crate::style;
use crate::widgets::{IconColor, IconKind, icon, preview, rounded_top};

#[derive(Clone, Copy, PartialEq)]
enum Import {
    Video,
    Web,
    Folder,
}

impl fmt::Display for Import {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Video => "Video files…",
            Self::Web => "Web page…",
            Self::Folder => "Scan folder…",
        })
    }
}

#[derive(Clone, PartialEq)]
struct DisplayOption {
    label: String,
    target: TargetMonitor,
}

impl fmt::Display for DisplayOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

pub(crate) fn display_picker(
    status: Option<&DaemonStatus>,
    target: &TargetMonitor,
) -> Element<'static, Message> {
    let mut options = vec![DisplayOption {
        label: "All displays".into(),
        target: TargetMonitor::All,
    }];
    if let Some(status) = status {
        for (i, monitor) in status.monitors.iter().enumerate() {
            let suffix = if monitor.is_primary { " (primary)" } else { "" };
            options.push(DisplayOption {
                label: format!("Display {}{suffix}", i + 1),
                target: TargetMonitor::Id(monitor.id.clone()),
            });
        }
    }
    let selected = options
        .iter()
        .find(|entry| &entry.target == target)
        .cloned();
    row![
        icon(IconKind::Monitor, 18.0, IconColor::Muted),
        pick_list(options, selected, |choice| Message::SelectTargetMonitor(
            choice.target
        ))
        .placeholder("Unavailable")
        .style(style::clean_pick_list)
        .menu_style(style::menu)
        .text_size(13)
        .padding([9, 12]),
    ]
    .spacing(9)
    .align_y(Alignment::Center)
    .into()
}

pub fn view<'a>(
    library: &'a LocalLibrary,
    status: Option<&'a DaemonStatus>,
    local_thumbs: &'a HashMap<String, image::Handle>,
    filter: LibraryFilter,
    search_query: &'a str,
    selected_target: &'a TargetMonitor,
) -> Element<'a, Message> {
    let favorites_only = filter == LibraryFilter::Favorites;
    let items = library.filtered(filter, search_query, false);
    let heading = if favorites_only {
        "Favorites"
    } else {
        "Library"
    };
    let import = pick_list(
        [Import::Video, Import::Web, Import::Folder],
        None::<Import>,
        |action| match action {
            Import::Video => Message::PickVideoFile,
            Import::Web => Message::PickWebFile,
            Import::Folder => Message::PickVideoFolder,
        },
    )
    .placeholder("+  Add wallpaper")
    .font(style::font_semibold())
    .width(158)
    .padding([9, 14])
    .text_size(13)
    .style(style::import_picker)
    .menu_style(style::menu);

    let header = row![
        text(heading).size(28).font(style::font_bold()),
        Space::with_width(Length::Fill),
        display_picker(status, selected_target),
        import,
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .height(38)
    .padding(iced::Padding::ZERO.right(10));

    let filters: Element<'a, Message> = if favorites_only {
        let count = items.len();
        text(format!(
            "{count} {}",
            if count == 1 {
                "wallpaper"
            } else {
                "wallpapers"
            }
        ))
        .size(14)
        .style(style::muted_text)
        .into()
    } else {
        let mut tabs = row![].spacing(4).align_y(Alignment::Center);
        for (label, category) in [
            ("All", LibraryFilter::All),
            ("Shaders", LibraryFilter::Shaders),
            ("Videos", LibraryFilter::Videos),
            ("Images", LibraryFilter::Images),
            ("Web", LibraryFilter::Web),
        ] {
            tabs = tabs.push(
                button(text(label).size(13).font(style::font_semibold()))
                    .padding([8, 12])
                    .style(style::segment_chip(filter == category))
                    .on_press(Message::FilterChanged(category)),
            );
        }
        tabs.into()
    };

    let toolbar = row![
        filters,
        Space::with_width(Length::Fill),
        container(gallery::search(
            "vesper-library-search",
            if favorites_only {
                "Search favorites"
            } else {
                "Search wallpapers"
            },
            search_query,
            Message::SearchChanged,
            None,
        ))
        .width(248),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .height(36)
    .padding(iced::Padding::ZERO.right(10));

    let body: Element<'a, Message> = if items.is_empty() {
        let (symbol, title, hint, action, label) = if !search_query.is_empty() {
            (
                IconKind::Grid,
                "No matching wallpapers",
                "Try a different name or clear your search.",
                Message::SearchChanged(String::new()),
                "Clear search",
            )
        } else if favorites_only {
            (
                IconKind::StarOutline,
                "No favorites yet",
                "Select the star on a wallpaper to save it here.",
                Message::SelectTab(NavTab::Library),
                "Browse library",
            )
        } else {
            (
                IconKind::Compass,
                "No wallpapers in this category",
                "Add a local wallpaper or explore the online catalog.",
                Message::SelectTab(NavTab::Discover),
                "Discover wallpapers",
            )
        };
        container(
            column![
                icon(symbol, 32.0, IconColor::Primary),
                text(title).size(19).font(style::font_semibold()),
                text(hint).size(13).style(style::muted_text),
                button(text(label).size(13).font(style::font_semibold()))
                    .padding([9, 16])
                    .style(style::subtle_button)
                    .on_press(action),
            ]
            .spacing(12)
            .align_x(Alignment::Center),
        )
        .center(Length::Fill)
        .into()
    } else {
        responsive(move |bounds| {
            gallery::scroll(gallery::grid(items.len(), bounds, |i, height| {
                view_card(items[i], status, selected_target, local_thumbs, height)
            }))
        })
        .into()
    };

    column![header, toolbar, body]
        .spacing(18)
        .height(Length::Fill)
        .into()
}

fn view_card<'a>(
    item: &'a LibraryItem,
    status: Option<&DaemonStatus>,
    target: &TargetMonitor,
    local_thumbs: &HashMap<String, image::Handle>,
    height: f32,
) -> Element<'a, Message> {
    let active_count = status.map_or(0, |s| {
        crate::library::target_assignments(s, target)
            .filter(|a| item.matches_source(&a.source))
            .count()
    });
    let is_active = active_count > 0;
    let partial =
        *target == TargetMonitor::All && status.is_some_and(|s| active_count < s.monitors.len());
    let media = preview(item, local_thumbs.get(&item.id), Length::Fill, height);
    let favorite = tooltip(
        button(icon(
            if item.favorite {
                IconKind::StarFilled
            } else {
                IconKind::StarOutline
            },
            17.0,
            IconColor::Custom(if item.favorite {
                style::STAR
            } else {
                Color::WHITE
            }),
        ))
        .padding(7)
        .style(style::glass_icon_button)
        .on_press(Message::ToggleFavorite(item.id.clone())),
        container(
            text(if item.favorite {
                "Remove from favorites"
            } else {
                "Add to favorites"
            })
            .size(12),
        )
        .padding([5, 9])
        .style(style::tooltip_box),
        tooltip::Position::Left,
    );
    let mut overlay = row![].padding(12).align_y(Alignment::Center);
    if is_active {
        let label = if partial {
            format!(
                "Active on {active_count} {}",
                if active_count == 1 {
                    "display"
                } else {
                    "displays"
                }
            )
        } else {
            "Active".into()
        };
        overlay = overlay.push(
            container(
                row![
                    icon(IconKind::Dot, 9.0, IconColor::Primary),
                    text(label)
                        .size(12)
                        .font(style::font_semibold())
                        .color(Color::WHITE),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([5, 10])
            .style(style::glass_label),
        );
    }
    let banner = stack![
        rounded_top(media, height, false),
        overlay.push(Space::with_width(Length::Fill)).push(favorite)
    ];

    let mut actions = row![].spacing(6).align_y(Alignment::Center);
    if !item.builtin {
        actions = actions.push(tooltip(
            button(icon(IconKind::Trash, 16., IconColor::Muted))
                .padding(8)
                .style(style::window_control_button)
                .on_press(Message::RemoveItem(item.id.clone())),
            container(text("Remove from library").size(12))
                .padding([5, 9])
                .style(style::tooltip_box),
            tooltip::Position::Top,
        ));
    }
    actions = actions.push(
        button(
            text(if is_active && !partial {
                "Reapply"
            } else {
                "Apply"
            })
            .size(13)
            .font(style::font_semibold()),
        )
        .padding([7, 16])
        .style(style::apply_button)
        .on_press(Message::ApplyItem(item.id.clone())),
    );
    let subtitle = match &item.source {
        WallpaperSource::Shader { id } => match id.as_str() {
            "vesper-aurora" => "Shader  ·  Northern lights",
            "vesper-waves" => "Shader  ·  Light ribbons",
            "vesper-dusk" => "Shader  ·  Twilight hills",
            "vesper-spectrum" => "Shader  ·  Audio visualizer",
            _ => item.kind_badge(),
        },
        _ => item.kind_badge(),
    };
    let footer = gallery::details(&item.title, subtitle, &item.subtitle, actions);
    container(column![banner, footer])
        .width(Length::Fill)
        .style(style::media_card(is_active))
        .into()
}
