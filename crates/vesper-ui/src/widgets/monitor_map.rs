use iced::alignment::{Horizontal, Vertical};
use iced::mouse;
use iced::widget::canvas::{self, Event, Geometry, Path, Stroke, Text};
use iced::{Color, Point, Rectangle, Renderer, Size, Theme};
use vesper_protocol::{MonitorId, MonitorInfo, TargetMonitor};

/// Interactive proportional 2D spatial diagram of all detected displays.
///
/// Clicking any display box selects that display as the active target monitor.
pub struct MonitorMapCanvas<'a> {
    monitors: &'a [MonitorInfo],
    selected: &'a TargetMonitor,
    on_select: fn(TargetMonitor) -> crate::app::Message,
}

impl<'a> MonitorMapCanvas<'a> {
    pub fn new(
        monitors: &'a [MonitorInfo],
        selected: &'a TargetMonitor,
        on_select: fn(TargetMonitor) -> crate::app::Message,
    ) -> Self {
        Self {
            monitors,
            selected,
            on_select,
        }
    }

    fn compute_layout(&self, bounds_size: Size) -> Vec<(MonitorId, Rectangle, &MonitorInfo)> {
        if self.monitors.is_empty() {
            return Vec::new();
        }

        let min_x = self.monitors.iter().map(|m| m.bounds.x).min().unwrap_or(0) as f32;
        let min_y = self.monitors.iter().map(|m| m.bounds.y).min().unwrap_or(0) as f32;
        let max_x = self
            .monitors
            .iter()
            .map(|m| m.bounds.x + m.bounds.width as i32)
            .max()
            .unwrap_or(1920) as f32;
        let max_y = self
            .monitors
            .iter()
            .map(|m| m.bounds.y + m.bounds.height as i32)
            .max()
            .unwrap_or(1080) as f32;

        let span_w = (max_x - min_x).max(1.0);
        let span_h = (max_y - min_y).max(1.0);

        let pad = 22.0;
        let avail_w = (bounds_size.width - pad * 2.0).max(10.0);
        let avail_h = (bounds_size.height - pad * 2.0).max(10.0);
        let scale = (avail_w / span_w).min(avail_h / span_h);

        let total_w = span_w * scale;
        let total_h = span_h * scale;
        let offset_x = (bounds_size.width - total_w) * 0.5;
        let offset_y = (bounds_size.height - total_h) * 0.5;

        self.monitors
            .iter()
            .map(|m| {
                let x = offset_x + (m.bounds.x as f32 - min_x) * scale + 3.0;
                let y = offset_y + (m.bounds.y as f32 - min_y) * scale + 3.0;
                let w = (m.bounds.width as f32 * scale - 6.0).max(36.0);
                let h = (m.bounds.height as f32 * scale - 6.0).max(28.0);
                (
                    m.id.clone(),
                    Rectangle::new(Point::new(x, y), Size::new(w, h)),
                    m,
                )
            })
            .collect()
    }
}

impl canvas::Program<crate::app::Message> for MonitorMapCanvas<'_> {
    type State = ();

    fn update(
        &self,
        _state: &mut Self::State,
        event: Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (canvas::event::Status, Option<crate::app::Message>) {
        if let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event {
            if let Some(local_pos) = cursor.position_in(bounds) {
                for (id, rect, _) in self.compute_layout(bounds.size()) {
                    if rect.contains(local_pos) {
                        return (
                            canvas::event::Status::Captured,
                            Some((self.on_select)(TargetMonitor::Id(id))),
                        );
                    }
                }
            }
        }
        (canvas::event::Status::Ignored, None)
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if let Some(local_pos) = cursor.position_in(bounds) {
            for (_, rect, _) in self.compute_layout(bounds.size()) {
                if rect.contains(local_pos) {
                    return mouse::Interaction::Pointer;
                }
            }
        }
        mouse::Interaction::default()
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let p = theme.palette();
        let ext = theme.extended_palette();
        let local_cursor = cursor.position_in(bounds);

        // Subtle dot-grid backdrop
        let dot_color = crate::style::subtle_border(theme);
        let step = 20.0;
        let mut y = 12.0;
        while y < bounds.height {
            let mut x = 12.0;
            while x < bounds.width {
                frame.fill(&Path::circle(Point::new(x, y), 1.0), dot_color);
                x += step;
            }
            y += step;
        }

        for (idx, (id, rect, mon)) in self.compute_layout(bounds.size()).into_iter().enumerate() {
            let is_targeted = match self.selected {
                TargetMonitor::All => true,
                TargetMonitor::Primary => mon.is_primary,
                TargetMonitor::Id(sel) => sel == &id,
            };
            let is_hovered = local_cursor.is_some_and(|pt| rect.contains(pt));

            let fill_color = if is_targeted {
                Color {
                    a: if is_hovered { 0.16 } else { 0.07 },
                    ..p.primary
                }
            } else if is_hovered {
                ext.background.strong.color
            } else {
                ext.background.weak.color
            };

            let border_color = if is_targeted {
                p.primary
            } else {
                Color { a: 0.35, ..p.text }
            };

            let box_path = Path::rounded_rectangle(rect.position(), rect.size(), 10.0.into());
            frame.fill(&box_path, fill_color);
            frame.stroke(
                &box_path,
                Stroke::default()
                    .with_width(if is_targeted { 2.0 } else { 1.2 })
                    .with_color(border_color),
            );

            // Monitor label + resolution centered inside rectangle
            let center = rect.center();
            let compact = rect.width < 135.0 || rect.height < 58.0;
            let title = if compact {
                (idx + 1).to_string()
            } else if mon.is_primary {
                format!("Display {} (Primary)", idx + 1)
            } else {
                format!("Display {}", idx + 1)
            };
            frame.fill_text(Text {
                content: title,
                position: Point::new(center.x, if compact { center.y } else { center.y - 10.0 }),
                color: p.text,
                size: 13.0.into(),
                font: crate::style::font_semibold(),
                horizontal_alignment: Horizontal::Center,
                vertical_alignment: Vertical::Center,
                ..Text::default()
            });

            if compact {
                continue;
            }
            frame.fill_text(Text {
                font: crate::style::UI_FONT,
                content: format!(
                    "{} × {}  ·  {}%",
                    mon.bounds.width, mon.bounds.height, mon.scale_percent
                ),
                position: Point::new(center.x, center.y + 10.0),
                color: Color { a: 0.72, ..p.text },
                size: 11.0.into(),
                horizontal_alignment: Horizontal::Center,
                vertical_alignment: Vertical::Center,
                ..Text::default()
            });
        }

        vec![frame.into_geometry()]
    }
}
