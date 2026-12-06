use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke, gradient};
use iced::{Color, Point, Rectangle, Renderer, Size, Theme};
use vesper_protocol::WallpaperSource;

/// Visual preset rendered on a wallpaper card's GPU-cached preview banner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewArtwork {
    Aurora,
    SilkWaves,
    Dusk,
    Spectrum,
    Video { accent_rgb: [u8; 3] },
    Web { accent_rgb: [u8; 3] },
    Image { accent_rgb: [u8; 3] },
}

impl PreviewArtwork {
    pub fn from_source(source: &WallpaperSource, accent_rgb: [u8; 3]) -> Self {
        match source {
            WallpaperSource::Shader { id } => match id.as_str() {
                "vesper-aurora" => Self::Aurora,
                "vesper-waves" => Self::SilkWaves,
                "vesper-dusk" => Self::Dusk,
                "vesper-spectrum" => Self::Spectrum,
                _ => Self::Aurora,
            },
            WallpaperSource::Video { .. } => Self::Video { accent_rgb },
            WallpaperSource::Web { .. } => Self::Web { accent_rgb },
            WallpaperSource::Image { .. } => Self::Image { accent_rgb },
        }
    }
}

/// GPU-cached generative 16:9 wallpaper preview canvas.
///
/// Uses `canvas::Cache` so geometry is tessellated once and reused cleanly across frames
/// with negligible CPU/GPU cost.
pub struct PreviewBanner<'a> {
    artwork: PreviewArtwork,
    active: bool,
    cache: &'a canvas::Cache,
}

impl<'a> PreviewBanner<'a> {
    pub fn new(artwork: PreviewArtwork, active: bool, cache: &'a canvas::Cache) -> Self {
        Self {
            artwork,
            active,
            cache,
        }
    }
}

impl<Message> canvas::Program<Message> for PreviewBanner<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let geom = self.cache.draw(renderer, bounds.size(), |frame| {
            let size = frame.size();
            match &self.artwork {
                PreviewArtwork::Aurora => draw_aurora(frame, size),
                PreviewArtwork::SilkWaves => draw_silk_waves(frame, size),
                PreviewArtwork::Dusk => draw_dusk(frame, size),
                PreviewArtwork::Spectrum => draw_spectrum(frame, size),
                PreviewArtwork::Video { accent_rgb } => draw_video_card(frame, size, *accent_rgb),
                PreviewArtwork::Web { accent_rgb } => draw_web_card(frame, size, *accent_rgb),
                PreviewArtwork::Image { accent_rgb } => draw_image_card(frame, size, *accent_rgb),
            }

            // Subtle bottom gradient scrim so card text/badges remain legible.
            let scrim = gradient::Linear::new(
                Point::new(0.0, size.height * 0.55),
                Point::new(0.0, size.height),
            )
            .add_stop(0.0, Color::from_rgba(0.02, 0.03, 0.06, 0.0))
            .add_stop(1.0, Color::from_rgba(0.02, 0.03, 0.06, 0.72));
            frame.fill_rectangle(Point::ORIGIN, size, scrim);

            if self.active {
                let border = Path::rectangle(
                    Point::new(1.5, 1.5),
                    Size::new((size.width - 3.0).max(1.0), (size.height - 3.0).max(1.0)),
                );
                frame.stroke(
                    &border,
                    Stroke::default()
                        .with_width(2.0)
                        .with_color(Color::from_rgba(0.18, 0.90, 0.74, 0.85)),
                );
            }
        });

        vec![geom]
    }
}

fn draw_aurora(frame: &mut Frame, size: Size) {
    let bg = gradient::Linear::new(Point::ORIGIN, Point::new(0.0, size.height))
        .add_stop(0.0, Color::from_rgb(0.024, 0.035, 0.090))
        .add_stop(1.0, Color::from_rgb(0.055, 0.105, 0.185));
    frame.fill_rectangle(Point::ORIGIN, size, bg);

    // Subtle procedural starfield
    for i in 0..24 {
        let fx = ((i * 73 + 19) % 100) as f32 / 100.0;
        let fy = ((i * 41 + 11) % 62) as f32 / 100.0;
        let r = if i % 4 == 0 { 1.4 } else { 0.9 };
        let star = Path::circle(Point::new(fx * size.width, fy * size.height), r);
        frame.fill(&star, Color::from_rgba(0.88, 0.94, 1.0, 0.45));
    }

    // Layered emerald & violet aurora curtains
    let ribbons = [
        (0.42_f32, 0.14_f32, Color::from_rgba(0.10, 0.88, 0.70, 0.42), 26.0),
        (0.54_f32, -0.10_f32, Color::from_rgba(0.46, 0.30, 0.96, 0.36), 30.0),
        (0.48_f32, 0.08_f32, Color::from_rgba(0.16, 0.70, 0.98, 0.28), 18.0),
    ];

    for (base_y, amp, color, stroke_w) in ribbons {
        let path = Path::new(|b| {
            let steps = 28;
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let x = t * size.width;
                let y = size.height
                    * (base_y + amp * (t * std::f32::consts::TAU * 1.15).sin()
                        + 0.04 * (t * std::f32::consts::TAU * 2.3).cos());
                if i == 0 {
                    b.move_to(Point::new(x, y));
                } else {
                    b.line_to(Point::new(x, y));
                }
            }
        });
        frame.stroke(&path, Stroke::default().with_width(stroke_w).with_color(color));
    }
}

fn draw_silk_waves(frame: &mut Frame, size: Size) {
    let bg = gradient::Linear::new(Point::ORIGIN, Point::new(size.width, size.height))
        .add_stop(0.0, Color::from_rgb(0.032, 0.048, 0.125))
        .add_stop(1.0, Color::from_rgb(0.095, 0.075, 0.235));
    frame.fill_rectangle(Point::ORIGIN, size, bg);

    for layer in 0..5 {
        let fl = layer as f32;
        let phase = fl * 0.85;
        let base_y = 0.26 + fl * 0.11;
        let color = Color::from_rgba(
            0.28 + fl * 0.09,
            0.48 + (4.0 - fl) * 0.08,
            0.98,
            0.34,
        );

        let path = Path::new(|b| {
            let steps = 32;
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let x = t * size.width;
                let y = size.height
                    * (base_y
                        + 0.085 * (t * std::f32::consts::TAU * (1.2 + fl * 0.25) + phase).sin());
                if i == 0 {
                    b.move_to(Point::new(x, y));
                } else {
                    b.line_to(Point::new(x, y));
                }
            }
        });
        frame.stroke(
            &path,
            Stroke::default().with_width(4.5 + fl * 1.2).with_color(color),
        );
    }
}

fn draw_dusk(frame: &mut Frame, size: Size) {
    let sky = gradient::Linear::new(Point::ORIGIN, Point::new(0.0, size.height))
        .add_stop(0.0, Color::from_rgb(0.08, 0.05, 0.20))
        .add_stop(0.55, Color::from_rgb(0.38, 0.15, 0.38))
        .add_stop(0.95, Color::from_rgb(0.95, 0.46, 0.28));
    frame.fill_rectangle(Point::ORIGIN, size, sky);

    // Solar glow + orb
    let sun_center = Point::new(size.width * 0.56, size.height * 0.56);
    let glow = Path::circle(sun_center, size.height * 0.34);
    frame.fill(&glow, Color::from_rgba(1.0, 0.72, 0.38, 0.22));
    let sun = Path::circle(sun_center, size.height * 0.18);
    frame.fill(&sun, Color::from_rgba(1.0, 0.82, 0.52, 0.85));

    // Layered dusk hills
    let hills = [
        (0.70_f32, 0.06_f32, 0.4_f32, Color::from_rgb(0.14, 0.07, 0.20)),
        (0.81_f32, 0.045_f32, 1.9_f32, Color::from_rgb(0.06, 0.03, 0.11)),
    ];
    for (base_y, amp, phase, color) in hills {
        let path = Path::new(|b| {
            b.move_to(Point::new(0.0, size.height));
            let steps = 24;
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let x = t * size.width;
                let y = size.height * (base_y + amp * (t * std::f32::consts::TAU * 1.6 + phase).sin());
                b.line_to(Point::new(x, y));
            }
            b.line_to(Point::new(size.width, size.height));
            b.close();
        });
        frame.fill(&path, color);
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

fn draw_spectrum(frame: &mut Frame, size: Size) {
    let bg = gradient::Linear::new(Point::ORIGIN, Point::new(0.0, size.height))
        .add_stop(0.0, Color::from_rgb(0.028, 0.032, 0.072))
        .add_stop(1.0, Color::from_rgb(0.075, 0.048, 0.145));
    frame.fill_rectangle(Point::ORIGIN, size, bg);

    let ring = Path::circle(
        Point::new(size.width * 0.5, size.height * 0.52),
        size.height * 0.34,
    );
    frame.stroke(
        &ring,
        Stroke::default()
            .with_width(2.0)
            .with_color(Color::from_rgba(0.16, 0.88, 0.72, 0.35)),
    );

    const LEVELS: [f32; 16] = [
        0.42, 0.68, 0.85, 0.74, 0.58, 0.78, 0.92, 0.65, 0.52, 0.72, 0.60, 0.44, 0.55, 0.38, 0.30,
        0.24,
    ];
    let margin = size.width * 0.12;
    let span = size.width - margin * 2.0;
    let cell = span / 16.0;
    let bar_w = (cell * 0.62).max(2.0);
    let baseline = size.height * 0.76;

    for (i, &lvl) in LEVELS.iter().enumerate() {
        let frac = i as f32 / 15.0;
        let color = Color::from_rgb(
            0.12 * (1.0 - frac) + 0.68 * frac,
            0.90 * (1.0 - frac) + 0.34 * frac,
            0.72 * (1.0 - frac) + 0.98 * frac,
        );
        let h = lvl * size.height * 0.50;
        let x = margin + i as f32 * cell + (cell - bar_w) * 0.5;
        frame.fill_rectangle(Point::new(x, baseline - h), Size::new(bar_w, h), color);
        frame.fill_rectangle(
            Point::new(x, baseline + 2.0),
            Size::new(bar_w, h * 0.25),
            Color { a: 0.24, ..color },
        );
    }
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
        frame.stroke(&line, Stroke::default().with_width(1.0).with_color(grid_color));
        x += 24.0;
    }
    let mut y = 18.0;
    while y < size.height {
        let line = Path::line(Point::new(0.0, y), Point::new(size.width, y));
        frame.stroke(&line, Stroke::default().with_width(1.0).with_color(grid_color));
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
