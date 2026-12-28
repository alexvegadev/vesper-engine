use std::collections::HashMap;

use iced::widget::{
    Space, button, column, container, image as iced_image, pick_list, responsive, row, scrollable,
    stack, text,
};
use iced::{Alignment, Color, ContentFit, Element, Length, Padding};
use vesper_catalog::{CatalogEntry, CatalogProvider, PackageKind};

use super::gallery;
use crate::app::Message;
use crate::style;
use crate::widgets::{IconColor, IconKind, icon, rounded_top};

/// Online catalog sources available in Discover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiscoverSource {
    #[default]
    All,
    MotionBgs,
    LiveWallpapers4Free,
    Wallhaven,
    BingDaily,
    DenverCoder1,
}

impl std::fmt::Display for DiscoverSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

impl DiscoverSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All sources",
            Self::MotionBgs => "MotionBGS (Live)",
            Self::LiveWallpapers4Free => "LiveWP4Free (Live)",
            Self::Wallhaven => "Wallhaven",
            Self::BingDaily => "Bing Daily",
            Self::DenverCoder1 => "DenverCoder1",
        }
    }

    pub fn supports_search(self) -> bool {
        !matches!(self, Self::BingDaily)
    }

    pub fn supports_paging(self) -> bool {
        !matches!(self, Self::BingDaily)
    }

    pub fn search_placeholder(self) -> &'static str {
        match self {
            Self::All => "Search all sources",
            Self::MotionBgs | Self::LiveWallpapers4Free => "Search video wallpapers",
            Self::Wallhaven => "Search art and photography",
            Self::DenverCoder1 => "Search minimalist wallpapers",
            Self::BingDaily => "Bing Daily",
        }
    }
}

/// Unique key used to index catalog thumbnails in `VesperApp::catalog_thumbs`.
pub fn entry_thumb_key(entry: &CatalogEntry) -> String {
    format!("{}:{}", entry.provider.prefix(), entry.id)
}

#[allow(clippy::too_many_arguments)]
pub fn view<'a>(
    source: DiscoverSource,
    query: &'a str,
    page: u32,
    entries: &'a [CatalogEntry],
    thumbs: &'a HashMap<String, iced_image::Handle>,
    loading: bool,
    downloading_id: Option<&'a str>,
    error_msg: Option<&'a str>,
    display_picker: Element<'a, Message>,
) -> Element<'a, Message> {
    let mut header = row![
        text("Discover").size(28).font(style::font_bold()),
        Space::with_width(Length::Fill),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .height(38)
    .padding(Padding::ZERO.right(10));
    if !entries.is_empty() {
        header = header.push(
            text(format!("{} results  ·  Page {page}", entries.len()))
                .size(13)
                .style(style::muted_text),
        );
    }
    let header = header.push(display_picker);
    let provider = pick_list(
        [
            DiscoverSource::All,
            DiscoverSource::MotionBgs,
            DiscoverSource::LiveWallpapers4Free,
            DiscoverSource::Wallhaven,
            DiscoverSource::BingDaily,
            DiscoverSource::DenverCoder1,
        ],
        Some(source),
        Message::CatalogSourceSelected,
    )
    .text_size(13)
    .padding([9, 12])
    .style(style::clean_pick_list)
    .menu_style(style::menu);
    let mut toolbar = row![provider]
        .spacing(10)
        .align_y(Alignment::Center)
        .height(36)
        .padding(Padding::ZERO.right(10));
    let action = if source.supports_search() {
        toolbar = toolbar.push(gallery::search(
            "vesper-catalog-search",
            source.search_placeholder(),
            query,
            Message::CatalogQueryChanged,
            (!loading).then_some(Message::CatalogFetch),
        ));
        "Search"
    } else {
        toolbar = toolbar.push(
            text("Daily 4K photography")
                .size(13)
                .width(Length::Fill)
                .style(style::muted_text),
        );
        "Refresh"
    };
    let toolbar = toolbar.push(
        button(
            text(if loading { "Loading…" } else { action })
                .size(13)
                .font(style::font_semibold()),
        )
        .padding([9, 18])
        .style(style::primary_button)
        .on_press_maybe((!loading).then_some(Message::CatalogFetch)),
    );

    let body: Element<'a, Message> = if let Some(err) = error_msg {
        container(
            column![
                icon(IconKind::Compass, 32., IconColor::Muted),
                text("Couldn’t load the catalog")
                    .size(19)
                    .font(style::font_semibold()),
                container(
                    scrollable(text(err).size(13).style(style::muted_text))
                        .style(style::thin_scrollable)
                )
                .max_height(140),
                button(text("Retry").size(13).font(style::font_semibold()))
                    .padding([9, 18])
                    .style(style::subtle_button)
                    .on_press(Message::CatalogFetch),
            ]
            .max_width(420)
            .spacing(12)
            .align_x(Alignment::Center),
        )
        .center(Length::Fill)
        .into()
    } else if entries.is_empty() {
        let mut state = column![
            icon(IconKind::Compass, 32., IconColor::Primary),
            text(if loading {
                "Loading wallpapers…"
            } else {
                "No wallpapers found"
            })
            .size(19)
            .font(style::font_semibold()),
        ]
        .spacing(12)
        .align_x(Alignment::Center);
        if !loading {
            state = state.push(
                text("Try another search or choose a different source.")
                    .size(13)
                    .style(style::muted_text),
            );
            if page > 1 {
                state = state.push(
                    button(text("Previous page").size(13))
                        .padding([9, 18])
                        .style(style::subtle_button)
                        .on_press(Message::CatalogPrevPage),
                );
            }
        }
        container(state).center(Length::Fill).into()
    } else {
        responsive(move |bounds| {
            let mut grid = gallery::grid(entries.len(), bounds, |i, height| {
                view_catalog_card(&entries[i], thumbs, downloading_id, height)
            });
            if source.supports_paging() {
                let pager = row![
                    button(
                        row![
                            icon(IconKind::ChevronLeft, 13.0, IconColor::Text),
                            text("Previous").size(12).font(style::font_medium()),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center)
                    )
                    .padding(Padding::from([8, 14]))
                    .style(style::subtle_button)
                    .on_press_maybe((page > 1 && !loading).then_some(Message::CatalogPrevPage)),
                    Space::with_width(Length::Fill),
                    text(format!("Page {page}"))
                        .size(12)
                        .font(style::font_medium())
                        .style(style::muted_text),
                    Space::with_width(Length::Fill),
                    button(
                        row![
                            text(if loading { "Loading..." } else { "Next Page" })
                                .size(12)
                                .font(style::font_semibold()),
                            icon(IconKind::ChevronRight, 13.0, IconColor::Text),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center)
                    )
                    .padding(Padding::from([8, 16]))
                    .style(style::subtle_button)
                    .on_press_maybe((!loading).then_some(Message::CatalogNextPage)),
                ]
                .align_y(Alignment::Center)
                .padding(Padding::from([6, 0]));
                grid = grid.push(pager);
            }

            gallery::scroll(grid)
        })
        .into()
    };
    column![header, toolbar, body]
        .spacing(18)
        .height(Length::Fill)
        .into()
}

fn provider_accent(provider: CatalogProvider, fallback: [u8; 3]) -> Color {
    match provider {
        CatalogProvider::MotionBgs => Color::from_rgb(0.58, 0.40, 0.98),
        CatalogProvider::LiveWallpapers4Free => Color::from_rgb(0.94, 0.34, 0.62),
        CatalogProvider::BingDaily => Color::from_rgb(0.22, 0.72, 0.94),
        CatalogProvider::DenverCoder1 => Color::from_rgb(0.96, 0.64, 0.16),
        _ => Color::from_rgb8(fallback[0], fallback[1], fallback[2]),
    }
}

fn view_catalog_card<'a>(
    entry: &'a CatalogEntry,
    thumbs: &'a HashMap<String, iced_image::Handle>,
    downloading_id: Option<&'a str>,
    height: f32,
) -> Element<'a, Message> {
    let accent = provider_accent(entry.provider, entry.accent_rgb);
    let key = entry_thumb_key(entry);
    let is_busy = downloading_id == Some(entry.id.as_str());
    let is_video = entry.kind == PackageKind::Video;

    let media_surface: Element<'a, Message> = if let Some(handle) = thumbs.get(&key) {
        container(
            iced_image(handle.clone())
                .content_fit(ContentFit::Cover)
                .width(Length::Fill)
                .height(Length::Fixed(height)),
        )
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .clip(true)
        .into()
    } else {
        container(
            column![
                icon(
                    if is_video {
                        IconKind::Play
                    } else {
                        IconKind::Image
                    },
                    24.0,
                    IconColor::Custom(Color { a: 0.78, ..accent }),
                ),
                text(entry.provider.short_label())
                    .size(11)
                    .style(style::muted_text),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .center_x(Length::Fill)
        .center_y(Length::Fixed(height))
        .style(style::media_placeholder(accent))
        .into()
    };

    let badge = container(
        row![
            icon(
                if is_video {
                    IconKind::Play
                } else {
                    IconKind::Image
                },
                13.,
                IconColor::Custom(Color::WHITE)
            ),
            text(&entry.resolution)
                .size(11)
                .font(style::font_semibold())
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([5, 10])
    .style(style::glass_label);
    let media = stack![
        rounded_top(media_surface, height, false),
        container(badge).padding(12)
    ];
    let download = button(
        text(if is_busy {
            "Downloading…"
        } else {
            "Download & apply"
        })
        .size(12)
        .font(style::font_semibold()),
    )
    .padding([8, 10])
    .style(style::apply_button)
    .on_press_maybe((!is_busy).then(|| Message::CatalogDownloadAndApply(entry.clone())));
    let byline = if entry.author.is_empty() {
        entry.provider.short_label().to_string()
    } else {
        format!("{}  ·  {}", entry.provider.short_label(), entry.author)
    };
    let footer = gallery::details(&entry.title, byline, &entry.author, download);

    container(column![media, footer])
        .width(Length::Fill)
        .style(style::media_card(is_busy))
        .into()
}
