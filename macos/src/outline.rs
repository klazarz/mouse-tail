// The outline shares the trail's click-through canvases. Keep geometry in global
// AppKit points and convert to each canvas's local coordinates only when drawing.
use std::time::Instant;

use objc2_app_kit::{NSBezierPath, NSColor};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::settings::Preset;
use crate::trail::Trail;

const CORNER_RADIUS: f64 = 8.0;

#[derive(Default)]
pub struct Outline {
    frame: Option<NSRect>,
}

impl Outline {
    pub fn set_frame(&mut self, quartz_frame: Option<NSRect>, primary_screen_top: f64) {
        self.frame = quartz_frame
            .filter(|f| f.size.width > 0.0 && f.size.height > 0.0)
            .map(|f| {
                NSRect::new(
                    NSPoint::new(f.origin.x, primary_screen_top - f.origin.y - f.size.height),
                    f.size,
                )
            });
    }

    /// The border lies inside the window frame. Include the rounded corners
    /// and one point of antialiasing without repainting the window's interior.
    pub fn damage(&self, width: f64) -> [NSRect; 4] {
        let Some(frame) = self.frame else {
            return [NSRect::default(); 4];
        };
        let NSPoint { x, y } = frame.origin;
        let NSSize {
            width: w,
            height: h,
        } = frame.size;
        let depth = width + 2.0 + CORNER_RADIUS + 1.0;
        let dx = depth.min(w / 2.0);
        let dy = depth.min(h / 2.0);
        let rect = |x, y, w, h| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
        [
            rect(x, y, w, dy),
            rect(x, y + h - dy, w, dy),
            rect(x, y + dy, dx, h - 2.0 * dy),
            rect(x + w - dx, y + dy, dx, h - 2.0 * dy),
        ]
    }

    pub fn draw(&self, origin: NSPoint, trail: &Trail, now: Instant) {
        let Some(frame) = self.frame else { return };
        let style = trail.settings;
        let contrast = trail.preset == Preset::Custom && !style.animated;
        let outer_width = (style.width + if contrast { 2.0 } else { 0.0 })
            .min(frame.size.width / 2.0)
            .min(frame.size.height / 2.0);
        let inset = outer_width / 2.0;
        let size = NSSize::new(
            frame.size.width - outer_width,
            frame.size.height - outer_width,
        );
        let rect = NSRect::new(
            NSPoint::new(
                frame.origin.x - origin.x + inset,
                frame.origin.y - origin.y + inset,
            ),
            size,
        );
        let radius = CORNER_RADIUS.min(size.width / 2.0).min(size.height / 2.0);
        let border = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, radius, radius);
        if contrast {
            NSColor::colorWithWhite_alpha(0.0, style.opacity * (0.75 / 0.95)).setStroke();
            border.setLineWidth(outer_width);
            border.stroke();
        }
        let [r, g, b] = trail.color_at_sample(now);
        NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, style.opacity).setStroke();
        border.setLineWidth(style.width.min(outer_width));
        border.stroke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damage_covers_edges_and_corners_but_excludes_window_center() {
        let outline = Outline {
            frame: Some(NSRect::new(
                NSPoint::new(-200., 100.),
                NSSize::new(300., 200.),
            )),
        };
        let damage = outline.damage(8.);
        let damaged = |x, y| {
            damage.iter().any(|r| {
                x >= r.origin.x
                    && x < r.origin.x + r.size.width
                    && y >= r.origin.y
                    && y < r.origin.y + r.size.height
            })
        };
        for (x, y) in [
            (-200., 100.),
            (99., 299.),
            (-186., 114.),
            (-199., 200.),
            (0., 298.),
        ] {
            assert!(damaged(x, y));
        }
        assert!(!damaged(-50., 200.));
        assert!(!damaged(100., 299.));
    }

    #[test]
    fn converts_quartz_coordinates_for_displays_above_or_left_of_primary() {
        let mut outline = Outline::default();
        outline.set_frame(
            Some(NSRect::new(
                NSPoint::new(-300., -200.),
                NSSize::new(200., 100.),
            )),
            900.,
        );
        let frame = outline.frame.unwrap();
        assert_eq!(frame.origin, NSPoint::new(-300., 1000.));
        assert_eq!(
            outline.damage(2.)[1].origin.y + outline.damage(2.)[1].size.height,
            1100.
        );
        outline.set_frame(None, 900.);
        assert_eq!(outline.damage(2.), [NSRect::default(); 4]);
    }
}
