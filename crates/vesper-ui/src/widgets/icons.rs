use std::cell::Cell;

use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, LineCap, LineJoin, Path, Stroke};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

/// Crisp, DPI-independent vector icons rendered directly on the GPU via `iced::widget::canvas`
/// with per-widget `canvas::Cache` persistence (zero per-frame CPU Lyon tessellation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    Grid,
    StarOutline,
    StarFilled,
    Compass,
    Monitor,
    Sliders,
    Play,
    Image,
    Check,
    ChevronLeft,
    ChevronRight,
    Minimize,
    Maximize,
    Restore,
    Close,
    Trash,
    Pause,
    Next,
    Dot,
}

/// Optional explicit color or theme-derived color for an icon.
#[derive(Debug, Clone, Copy)]
pub enum IconColor {
    Primary,
    Text,
    Muted,
    Custom(Color),
}

pub fn icon<'a, Message: 'a>(kind: IconKind, size: f32, color: IconColor) -> Element<'a, Message> {
    iced::widget::canvas(VectorIcon { kind, color })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

struct VectorIcon {
    kind: IconKind,
    color: IconColor,
}

#[derive(Default)]
struct IconCacheState {
    cache: canvas::Cache,
    last_key: Cell<Option<(IconKind, u32)>>,
}

fn pack_color_rgba8(c: Color) -> u32 {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    let a = (c.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    r | (g << 8) | (b << 16) | (a << 24)
}

impl<Message> canvas::Program<Message> for VectorIcon {
    type State = IconCacheState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let color = match self.color {
            IconColor::Primary => theme.palette().primary,
            IconColor::Text => theme.palette().text,
            IconColor::Muted => crate::style::muted_text_color(theme),
            IconColor::Custom(c) => c,
        };

        let key = (self.kind, pack_color_rgba8(color));
        if state.last_key.get() != Some(key) {
            state.cache.clear();
            state.last_key.set(Some(key));
        }

        let geom = state.cache.draw(renderer, bounds.size(), |frame| {
            let s = frame.width().min(frame.height());
            let sw = (s * 0.092).clamp(1.2, 1.7);
            let stroke = Stroke::default()
                .with_width(sw)
                .with_color(color)
                .with_line_cap(LineCap::Round)
                .with_line_join(LineJoin::Round);

            match self.kind {
                IconKind::Grid => draw_grid(frame, s, stroke),
                IconKind::StarOutline => draw_star(frame, s, color, stroke, false),
                IconKind::StarFilled => draw_star(frame, s, color, stroke, true),
                IconKind::Compass => draw_compass(frame, s, color, stroke),
                IconKind::Monitor => draw_monitor(frame, s, stroke),
                IconKind::Sliders => draw_sliders(frame, s, color, stroke),
                IconKind::Play => draw_play(frame, s, color),
                IconKind::Image => draw_image(frame, s, color, stroke),
                IconKind::Check => draw_check(frame, s, stroke),
                IconKind::ChevronLeft => draw_chevron(frame, s, stroke, true),
                IconKind::ChevronRight => draw_chevron(frame, s, stroke, false),
                IconKind::Minimize => draw_minimize(frame, s, stroke),
                IconKind::Maximize => draw_maximize(frame, s, stroke),
                IconKind::Restore => draw_restore(frame, s, stroke),
                IconKind::Close => draw_close(frame, s, stroke),
                IconKind::Trash => {
                    for (x1, y1, x2, y2) in [
                        (0.13, 0.27, 0.87, 0.27),
                        (0.39, 0.12, 0.61, 0.12),
                        (0.24, 0.30, 0.28, 0.87),
                        (0.76, 0.30, 0.72, 0.87),
                        (0.28, 0.87, 0.72, 0.87),
                        (0.43, 0.44, 0.43, 0.70),
                        (0.57, 0.44, 0.57, 0.70),
                    ] {
                        frame.stroke(
                            &Path::line(Point::new(x1 * s, y1 * s), Point::new(x2 * s, y2 * s)),
                            stroke.with_width(s * 0.085),
                        );
                    }
                }
                IconKind::Pause => {
                    for x in [0.23, 0.57] {
                        frame.fill_rectangle(
                            Point::new(s * x, s * 0.16),
                            Size::new(s * 0.2, s * 0.68),
                            color,
                        );
                    }
                }
                IconKind::Next => {
                    let triangle = Path::new(|p| {
                        p.move_to(Point::new(s * 0.14, s * 0.16));
                        p.line_to(Point::new(s * 0.68, s * 0.50));
                        p.line_to(Point::new(s * 0.14, s * 0.84));
                        p.close();
                    });
                    frame.fill(&triangle, color);
                    frame.fill_rectangle(
                        Point::new(s * 0.72, s * 0.16),
                        Size::new(s * 0.14, s * 0.68),
                        color,
                    );
                }
                IconKind::Dot => {
                    let c = Path::circle(Point::new(s * 0.5, s * 0.5), s * 0.38);
                    frame.fill(&c, color);
                }
            }
        });

        vec![geom]
    }
}

fn draw_grid(frame: &mut Frame, s: f32, stroke: Stroke<'_>) {
    let pad = s * 0.14;
    let gap = s * 0.12;
    let cell = (s - pad * 2.0 - gap) * 0.5;
    for row in 0..2 {
        for col in 0..2 {
            let x = pad + col as f32 * (cell + gap);
            let y = pad + row as f32 * (cell + gap);
            let p =
                Path::rounded_rectangle(Point::new(x, y), Size::new(cell, cell), (s * 0.08).into());
            frame.stroke(&p, stroke);
        }
    }
}

fn draw_star(frame: &mut Frame, s: f32, color: Color, stroke: Stroke<'_>, filled: bool) {
    let cx = s * 0.5;
    let cy = s * 0.52;
    let outer = s * 0.40;
    let inner = s * 0.20;
    let path = Path::new(|b| {
        for i in 0..10 {
            let angle = -std::f32::consts::FRAC_PI_2 + (i as f32) * std::f32::consts::PI / 5.0;
            let r = if i % 2 == 0 { outer } else { inner };
            let pt = Point::new(cx + r * angle.cos(), cy + r * angle.sin());
            if i == 0 {
                b.move_to(pt);
            } else {
                b.line_to(pt);
            }
        }
        b.close();
    });
    if filled {
        frame.fill(&path, color);
    } else {
        frame.stroke(&path, stroke);
    }
}

fn draw_compass(frame: &mut Frame, s: f32, color: Color, stroke: Stroke<'_>) {
    let c = Point::new(s * 0.5, s * 0.5);
    let ring = Path::circle(c, s * 0.39);
    frame.stroke(&ring, stroke);

    let needle = Path::new(|b| {
        b.move_to(Point::new(s * 0.68, s * 0.32));
        b.line_to(Point::new(s * 0.56, s * 0.56));
        b.line_to(Point::new(s * 0.32, s * 0.68));
        b.line_to(Point::new(s * 0.44, s * 0.44));
        b.close();
    });
    frame.fill(&needle, color);
}

fn draw_monitor(frame: &mut Frame, s: f32, stroke: Stroke<'_>) {
    let screen = Path::rounded_rectangle(
        Point::new(s * 0.12, s * 0.16),
        Size::new(s * 0.76, s * 0.50),
        (s * 0.08).into(),
    );
    frame.stroke(&screen, stroke);

    let stand = Path::new(|b| {
        b.move_to(Point::new(s * 0.50, s * 0.66));
        b.line_to(Point::new(s * 0.50, s * 0.84));
        b.move_to(Point::new(s * 0.30, s * 0.84));
        b.line_to(Point::new(s * 0.70, s * 0.84));
    });
    frame.stroke(&stand, stroke);
}

fn draw_sliders(frame: &mut Frame, s: f32, color: Color, stroke: Stroke<'_>) {
    let rows = [
        (0.26_f32, 0.34_f32),
        (0.50_f32, 0.66_f32),
        (0.74_f32, 0.42_f32),
    ];
    for (y_f, knob_f) in rows {
        let y = s * y_f;
        let line = Path::line(Point::new(s * 0.14, y), Point::new(s * 0.86, y));
        frame.stroke(&line, stroke);
        let knob = Path::circle(Point::new(s * knob_f, y), s * 0.09);
        frame.fill(&knob, color);
    }
}

fn draw_play(frame: &mut Frame, s: f32, color: Color) {
    let tri = Path::new(|b| {
        b.move_to(Point::new(s * 0.28, s * 0.18));
        b.line_to(Point::new(s * 0.82, s * 0.50));
        b.line_to(Point::new(s * 0.28, s * 0.82));
        b.close();
    });
    frame.fill(&tri, color);
}

fn draw_image(frame: &mut Frame, s: f32, color: Color, stroke: Stroke<'_>) {
    let rect = Path::rounded_rectangle(
        Point::new(s * 0.12, s * 0.16),
        Size::new(s * 0.76, s * 0.68),
        (s * 0.09).into(),
    );
    frame.stroke(&rect, stroke);

    let sun = Path::circle(Point::new(s * 0.34, s * 0.38), s * 0.075);
    frame.fill(&sun, color);

    let hills = Path::new(|b| {
        b.move_to(Point::new(s * 0.16, s * 0.74));
        b.line_to(Point::new(s * 0.40, s * 0.52));
        b.line_to(Point::new(s * 0.58, s * 0.66));
        b.line_to(Point::new(s * 0.72, s * 0.50));
        b.line_to(Point::new(s * 0.86, s * 0.74));
    });
    frame.stroke(&hills, stroke);
}

fn draw_check(frame: &mut Frame, s: f32, stroke: Stroke<'_>) {
    let p = Path::new(|b| {
        b.move_to(Point::new(s * 0.18, s * 0.54));
        b.line_to(Point::new(s * 0.42, s * 0.76));
        b.line_to(Point::new(s * 0.84, s * 0.26));
    });
    frame.stroke(&p, stroke);
}

fn draw_chevron(frame: &mut Frame, s: f32, stroke: Stroke<'_>, left: bool) {
    let p = Path::new(|b| {
        if left {
            b.move_to(Point::new(s * 0.64, s * 0.20));
            b.line_to(Point::new(s * 0.34, s * 0.50));
            b.line_to(Point::new(s * 0.64, s * 0.80));
        } else {
            b.move_to(Point::new(s * 0.36, s * 0.20));
            b.line_to(Point::new(s * 0.66, s * 0.50));
            b.line_to(Point::new(s * 0.36, s * 0.80));
        }
    });
    frame.stroke(&p, stroke);
}

fn draw_minimize(frame: &mut Frame, s: f32, stroke: Stroke<'_>) {
    let line = Path::line(
        Point::new(s * 0.18, s * 0.54),
        Point::new(s * 0.82, s * 0.54),
    );
    frame.stroke(&line, stroke);
}

fn draw_maximize(frame: &mut Frame, s: f32, stroke: Stroke<'_>) {
    let rect = Path::rounded_rectangle(
        Point::new(s * 0.20, s * 0.20),
        Size::new(s * 0.60, s * 0.60),
        (s * 0.08).into(),
    );
    frame.stroke(&rect, stroke);
}

fn draw_restore(frame: &mut Frame, s: f32, stroke: Stroke<'_>) {
    let front = Path::rounded_rectangle(
        Point::new(s * 0.18, s * 0.32),
        Size::new(s * 0.50, s * 0.50),
        (s * 0.06).into(),
    );
    frame.stroke(&front, stroke);
    let back = Path::new(|b| {
        b.move_to(Point::new(s * 0.34, s * 0.32));
        b.line_to(Point::new(s * 0.34, s * 0.18));
        b.line_to(Point::new(s * 0.82, s * 0.18));
        b.line_to(Point::new(s * 0.82, s * 0.66));
        b.line_to(Point::new(s * 0.68, s * 0.66));
    });
    frame.stroke(&back, stroke);
}

fn draw_close(frame: &mut Frame, s: f32, stroke: Stroke<'_>) {
    let p = Path::new(|b| {
        b.move_to(Point::new(s * 0.22, s * 0.22));
        b.line_to(Point::new(s * 0.78, s * 0.78));
        b.move_to(Point::new(s * 0.78, s * 0.22));
        b.line_to(Point::new(s * 0.22, s * 0.78));
    });
    frame.stroke(&p, stroke);
}
