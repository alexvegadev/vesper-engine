use std::cell::Cell;

use iced::mouse;
use iced::widget::canvas::{Frame, Geometry, Path, Stroke, gradient};
use iced::widget::{canvas, image, stack};
use iced::{Color, ContentFit, Element, Length, Point, Rectangle, Renderer, Size, Theme};
use vesper_protocol::WallpaperSource;

use crate::app::Message;
use crate::library::LibraryItem;

/// Use the same image handle for the gallery, active scene and switcher.
pub fn preview<'a>(
    item: &LibraryItem,
    handle: Option<&image::Handle>,
    width: Length,
    height: f32,
) -> Element<'a, Message> {
    if let Some(handle) = handle {
        return image(handle.clone())
            .content_fit(ContentFit::Cover)
            .width(width)
            .height(height)
            .into();
    }

    let rgb = item.accent_rgb;
    let fallback = match item.source {
        WallpaperSource::Video { .. } => Fallback::Video(rgb),
        WallpaperSource::Web { .. } => Fallback::Web(rgb),
        WallpaperSource::Image { .. } | WallpaperSource::Shader { .. } => Fallback::Image(rgb),
    };
    canvas(fallback).width(width).height(height).into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fallback {
    Video([u8; 3]),
    Web([u8; 3]),
    Image([u8; 3]),
}

#[derive(Default)]
struct PreviewState {
    cache: canvas::Cache,
    artwork: Cell<Option<Fallback>>,
}

impl canvas::Program<Message> for Fallback {
    type State = PreviewState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        // A filtered or reordered gallery can reuse the widget for another source.
        if state.artwork.replace(Some(*self)) != Some(*self) {
            state.cache.clear();
        }
        vec![state.cache.draw(renderer, bounds.size(), |frame| {
            let size = frame.size();
            match *self {
                Self::Video(rgb) => draw_video_card(frame, size, rgb),
                Self::Web(rgb) => draw_web_card(frame, size, rgb),
                Self::Image(rgb) => draw_image_card(frame, size, rgb),
            }
        })]
    }
}

/// Iced 0.13 clips images to rectangles. Cover the top corners in the
/// surrounding surface color, leaving the media cropped with ContentFit::Cover.
pub fn rounded_top<'a>(
    media: Element<'a, Message>,
    height: f32,
    sidebar: bool,
) -> Element<'a, Message> {
    stack![
        media,
        canvas(Corners(sidebar)).width(Length::Fill).height(height)
    ]
    .into()
}

struct Corners(bool);

impl canvas::Program<Message> for Corners {
    type State = (canvas::Cache, Cell<Option<Color>>);

    fn draw(
        &self,
        (cache, previous): &Self::State,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let bg = if self.0 {
            crate::style::surface_rail(theme)
        } else {
            theme.palette().background
        };
        if previous.replace(Some(bg)) != Some(bg) {
            cache.clear();
        }
        vec![cache.draw(renderer, bounds.size(), |frame| {
            let radius = 12.0;
            let width = bounds.width;
            for (x, dir) in [(0.0, 1.0), (width, -1.0)] {
                let path = Path::new(|p| {
                    p.move_to(Point::new(x, 0.0));
                    p.line_to(Point::new(x + dir * radius, 0.0));
                    p.bezier_curve_to(
                        Point::new(x + dir * radius * 0.448, 0.0),
                        Point::new(x, radius * 0.448),
                        Point::new(x, radius),
                    );
                    p.close();
                });
                frame.fill(&path, bg);
            }
        })]
    }
}

fn draw_video_card(frame: &mut Frame, size: Size, rgb: [u8; 3]) {
    let accent = Color::from_rgb8(rgb[0], rgb[1], rgb[2]);
    let dark = Color::from_rgb(0.05, 0.06, 0.10);
    let bg = gradient::Linear::new(Point::ORIGIN, Point::new(size.width, size.height))
        .add_stop(0.0, Color { a: 0.42, ..accent })
        .add_stop(0.65, dark)
        .add_stop(1.0, Color::from_rgb(0.03, 0.04, 0.08));
    frame.fill_rectangle(Point::ORIGIN, size, bg);

    // Decorative angled light bars
    let stripe = Path::new(|b| {
        b.move_to(Point::new(size.width * 0.62, 0.0));
        b.line_to(Point::new(size.width * 0.82, 0.0));
        b.line_to(Point::new(size.width * 0.68, size.height));
        b.line_to(Point::new(size.width * 0.48, size.height));
        b.close();
    });
    frame.fill(&stripe, Color { a: 0.14, ..accent });

    // Centered circular play badge
    let center = Point::new(size.width * 0.5, size.height * 0.46);
    let badge_r = (size.height * 0.21).clamp(14.0, 24.0);
    let circle = Path::circle(center, badge_r);
    frame.fill(&circle, Color::from_rgba(0.04, 0.06, 0.10, 0.72));
    frame.stroke(
        &circle,
        Stroke::default()
            .with_width(1.6)
            .with_color(Color { a: 0.85, ..accent }),
    );

    let tri = Path::new(|b| {
        let r = badge_r * 0.45;
        b.move_to(Point::new(center.x - r * 0.55, center.y - r * 0.85));
        b.line_to(Point::new(center.x + r * 0.95, center.y));
        b.line_to(Point::new(center.x - r * 0.55, center.y + r * 0.85));
        b.close();
    });
    frame.fill(&tri, Color::WHITE);
}

fn draw_web_card(frame: &mut Frame, size: Size, rgb: [u8; 3]) {
    let accent = Color::from_rgb8(rgb[0], rgb[1], rgb[2]);
    let bg = gradient::Linear::new(Point::ORIGIN, Point::new(size.width, size.height))
        .add_stop(0.0, Color::from_rgb(0.035, 0.055, 0.11))
        .add_stop(1.0, Color::from_rgb(0.06, 0.09, 0.18));
    frame.fill_rectangle(Point::ORIGIN, size, bg);

    // Subtle geometric web grid lines
    let grid_color = Color { a: 0.14, ..accent };
    let mut x = 18.0;
    while x < size.width {
        let line = Path::line(Point::new(x, 0.0), Point::new(x, size.height));
        frame.stroke(
            &line,
            Stroke::default().with_width(1.0).with_color(grid_color),
        );
        x += 24.0;
    }
    let mut y = 18.0;
    while y < size.height {
        let line = Path::line(Point::new(0.0, y), Point::new(size.width, y));
        frame.stroke(
            &line,
            Stroke::default().with_width(1.0).with_color(grid_color),
        );
        y += 24.0;
    }

    // Glowing WebGL cube/diamond emblem in center
    let c = Point::new(size.width * 0.5, size.height * 0.48);
    let r = (size.height * 0.24).clamp(14.0, 26.0);
    let diamond = Path::new(|b| {
        b.move_to(Point::new(c.x, c.y - r));
        b.line_to(Point::new(c.x + r, c.y));
        b.line_to(Point::new(c.x, c.y + r));
        b.line_to(Point::new(c.x - r, c.y));
        b.close();
    });
    frame.fill(&diamond, Color { a: 0.24, ..accent });
    frame.stroke(
        &diamond,
        Stroke::default().with_width(1.8).with_color(accent),
    );
}

fn draw_image_card(frame: &mut Frame, size: Size, rgb: [u8; 3]) {
    let accent = Color::from_rgb8(rgb[0], rgb[1], rgb[2]);
    let bg = gradient::Linear::new(Point::ORIGIN, Point::new(0.0, size.height))
        .add_stop(0.0, Color { a: 0.48, ..accent })
        .add_stop(1.0, Color::from_rgb(0.04, 0.05, 0.09));
    frame.fill_rectangle(Point::ORIGIN, size, bg);

    // Stylized scenic mountain silhouette + sun badge
    let sun = Path::circle(Point::new(size.width * 0.72, size.height * 0.30), 12.0);
    frame.fill(&sun, Color::from_rgba(1.0, 0.94, 0.80, 0.75));

    let peak1 = Path::new(|b| {
        b.move_to(Point::new(0.0, size.height));
        b.line_to(Point::new(size.width * 0.34, size.height * 0.44));
        b.line_to(Point::new(size.width * 0.68, size.height));
        b.close();
    });
    frame.fill(&peak1, Color::from_rgba(0.06, 0.08, 0.14, 0.82));

    let peak2 = Path::new(|b| {
        b.move_to(Point::new(size.width * 0.38, size.height));
        b.line_to(Point::new(size.width * 0.76, size.height * 0.50));
        b.line_to(Point::new(size.width, size.height));
        b.close();
    });
    frame.fill(&peak2, Color::from_rgba(0.03, 0.04, 0.08, 0.90));
}
