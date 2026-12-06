use std::collections::HashMap;

use iced::widget::{
    Column, Row, Space, button, column, container, image as iced_image, responsive, row, scrollable,
    stack, text, text_input,
};
use iced::{Alignment, Color, ContentFit, Element, Length, Padding};
use vesper_catalog::{CatalogEntry, CatalogProvider, PackageKind};

use crate::app::Message;
use crate::style;
use crate::widgets::{IconColor, IconKind, icon};

/// Filterable source tabs in Discover Online (matching Aura's Explore catalog sources).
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

impl DiscoverSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All Sources",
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
            Self::All => "Search live MP4 & UHD wallpapers across all 5 Aura sources...",
            Self::MotionBgs => "Search MotionBGS 4K/HD animated live wallpapers...",
            Self::LiveWallpapers4Free => "Search LiveWallpapers4Free animated video backgrounds...",
            Self::Wallhaven => "Search Wallhaven UHD photography & art (e.g. cyberpunk, aurora)...",
            Self::DenverCoder1 => "Filter DenverCoder1 minimalist collection (e.g. forest, mountain)...",
            Self::BingDaily => "Bing Daily updates every day automatically...",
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
) -> Element<'a, Message> {
    let hero = row![
        column![
            text("Discover")
                .size(22)
                .font(style::font_bold()),
            text("Live MP4 scenes & UHD artwork from Aura's open wallpaper sources")
                .size(12)
                .style(style::muted_text),
        ]
        .spacing(2),
        Space::with_width(Length::Fill),
        container(
            text(if loading {
                "Syncing feeds...".to_string()
            } else {
                format!("{} wallpapers | Page {}", entries.len(), page)
            })
            .size(11)
            .font(style::font_medium())
            .style(style::muted_text)
        )
        .padding(Padding::from([5, 11]))
        .style(style::count_badge(false)),
    ]
    .align_y(Alignment::Center);

    let source_chip = |s: DiscoverSource| {
        button(
            text(s.label())
                .size(12)
                .font(if source == s {
                    style::font_semibold()
                } else {
                    style::font_medium()
                }),
        )
        .padding(Padding::from([7, 13]))
        .style(style::segment_chip(source == s))
        .on_press(Message::CatalogSourceSelected(s))
    };

    let source_bar = row![
        source_chip(DiscoverSource::All),
        source_chip(DiscoverSource::MotionBgs),
        source_chip(DiscoverSource::LiveWallpapers4Free),
        source_chip(DiscoverSource::Wallhaven),
        source_chip(DiscoverSource::BingDaily),
        source_chip(DiscoverSource::DenverCoder1),
    ]
    .spacing(7)
    .align_y(Alignment::Center);

    let search_bar: Element<'a, Message> = if source.supports_search() {
        row![
            text_input(source.search_placeholder(), query)
                .id(text_input::Id::new("vesper-catalog-search"))
                .on_input(Message::CatalogQueryChanged)
                .on_submit(Message::CatalogFetch)
                .padding(Padding::from([10, 14]))
                .size(13)
                .style(style::search_input)
                .width(Length::Fill),
            button(
                text(if loading { "Loading..." } else { "Search" })
                    .size(13)
                    .font(style::font_semibold())
            )
            .padding(Padding::from([10, 18]))
            .style(style::primary_button)
            .on_press_maybe((!loading).then_some(Message::CatalogFetch)),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
    } else {
        row![
            text("Daily curated 3840x2160 Bing photography - cached locally as verified Vesper packages.")
                .size(12)
                .style(style::muted_text),
            Space::with_width(Length::Fill),
            button(
                text(if loading { "Loading..." } else { "Refresh Feed" })
                    .size(12)
                    .font(style::font_semibold())
            )
            .padding(Padding::from([8, 16]))
            .style(style::primary_button)
            .on_press_maybe((!loading).then_some(Message::CatalogFetch)),
        ]
        .align_y(Alignment::Center)
        .into()
    };

    let header = column![hero, source_bar, search_bar].spacing(12);

    let body: Element<'a, Message> = if let Some(err) = error_msg {
        container(
            column![
                text("Could Not Reach Catalog").size(17).font(style::font_semibold()),
                text(err).size(12).style(style::muted_text),
                Space::with_height(8),
                button(text("Retry").size(13).font(style::font_semibold()))
                    .padding(Padding::from([9, 20]))
                    .style(style::primary_button)
                    .on_press(Message::CatalogFetch),
            ]
            .spacing(6)
            .align_x(Alignment::Center),
        )
        .padding(48)
        .width(Length::Fill)
        .center_x(Length::Fill)
        .into()
    } else if loading && entries.is_empty() {
        container(
            column![
                text("Fetching live & UHD wallpapers...")
                    .size(15)
                    .font(style::font_medium()),
                text("Pulling results and thumbnail previews from online catalogs")
                    .size(12)
                    .style(style::muted_text),
            ]
            .spacing(6)
            .align_x(Alignment::Center),
        )
        .padding(56)
        .width(Length::Fill)
        .center_x(Length::Fill)
        .into()
    } else if entries.is_empty() {
        container(
            column![
                text("No Wallpapers Found").size(17).font(style::font_semibold()),
                text("Try a different search term or switch to another catalog source.")
                    .size(12)
                    .style(style::muted_text),
                Space::with_height(8),
                button(text("Reload Catalog").size(13).font(style::font_semibold()))
                    .padding(Padding::from([9, 18]))
                    .style(style::primary_button)
                    .on_press(Message::CatalogFetch),
            ]
            .spacing(6)
            .align_x(Alignment::Center),
        )
        .padding(56)
        .width(Length::Fill)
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
            for chunk in entries.chunks(cols) {
                let mut r = Row::new().spacing(16).width(Length::Fill);
                for entry in chunk {
                    r = r.push(view_catalog_card(entry, thumbs, downloading_id));
                }
                for _ in chunk.len()..cols {
                    r = r.push(Space::with_width(Length::Fill));
                }
                grid = grid.push(r);
            }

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

    column![header, body]
        .spacing(16)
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

fn truncate_chars(s: &str, max: usize) -> String {
    let mut chars = s.chars();
    let taken: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{taken}...")
    } else {
        taken
    }
}

fn view_catalog_card<'a>(
    entry: &'a CatalogEntry,
    thumbs: &'a HashMap<String, iced_image::Handle>,
    downloading_id: Option<&'a str>,
) -> Element<'a, Message> {
    const PREVIEW_H: f32 = 166.0;

    let accent = provider_accent(entry.provider, entry.accent_rgb);
    let key = entry_thumb_key(entry);
    let is_busy = downloading_id == Some(entry.id.as_str());
    let is_video = entry.kind == PackageKind::Video;

    // Real decoded GPU thumbnail image or sleek loading placeholder
    let media_surface: Element<'a, Message> = if let Some(handle) = thumbs.get(&key) {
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
                text("Loading preview...")
                    .size(11)
                    .style(style::muted_text),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fixed(PREVIEW_H))
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(style::media_placeholder(accent))
        .into()
    };

    let kind_color = if is_video {
        Color::from_rgb(0.68, 0.48, 1.0)
    } else {
        Color::from_rgb(0.18, 0.88, 0.72)
    };
    let kind_text = if is_video { "LIVE MP4" } else { "UHD IMAGE" };

    let top_overlay = row![
        container(
            row![
                icon(
                    if is_video {
                        IconKind::Play
                    } else {
                        IconKind::Image
                    },
                    10.0,
                    IconColor::Custom(kind_color),
                ),
                text(kind_text)
                    .size(10)
                    .font(style::font_bold())
                    .color(kind_color),
            ]
            .spacing(5)
            .align_y(Alignment::Center)
        )
        .padding(Padding::from([4, 9]))
        .style(style::glass_pill(kind_color)),
        Space::with_width(Length::Fill),
        container(
            text(entry.provider.short_label())
                .size(10)
                .font(style::font_semibold())
                .color(Color::WHITE)
        )
        .padding(Padding::from([3, 9]))
        .style(style::glass_pill(accent)),
    ]
    .padding(10)
    .align_y(Alignment::Center);

    let bottom_overlay = row![
        container(
            text(&entry.resolution)
                .size(10)
                .font(style::font_medium())
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.90))
        )
        .padding(Padding::from([3, 8]))
        .style(style::glass_pill(Color::WHITE)),
        Space::with_width(Length::Fill),
    ]
    .padding(10);

    let media_block = stack![
        media_surface,
        column![top_overlay, Space::with_height(Length::Fill), bottom_overlay]
            .height(Length::Fixed(PREVIEW_H)),
    ];

    let title_str = truncate_chars(&entry.title, 36);
    let author_str = truncate_chars(&entry.author, 42);
    let btn_label = if is_busy {
        "Downloading..."
    } else if is_video {
        "Download & Play"
    } else {
        "Download & Apply"
    };

    let footer = column![
        text(title_str).size(14).font(style::font_semibold()),
        text(author_str).size(11).style(style::muted_text),
        Space::with_height(6),
        row![
            Space::with_width(Length::Fill),
            button(text(btn_label).size(12).font(style::font_semibold()))
                .padding(Padding::from([7, 15]))
                .style(style::primary_button)
                .on_press_maybe((!is_busy).then(|| Message::CatalogDownloadAndApply(entry.clone()))),
        ]
        .align_y(Alignment::Center),
    ]
    .spacing(3)
    .padding(Padding::from([12, 14]));

    container(column![media_block, footer])
        .width(Length::Fill)
        .clip(true)
        .style(style::card(is_busy))
        .into()
}
