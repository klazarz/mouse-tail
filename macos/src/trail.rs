use std::collections::VecDeque;
use std::time::{Duration, Instant};

use objc2_app_kit::NSGraphicsContext;
use objc2_core_graphics::{
    kCGColorSpaceSRGB, CGColorSpace, CGContext, CGGradient, CGGradientDrawingOptions, CGLineCap,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::settings::{Preset, Settings};

const OUTLINE_EXTRA_WIDTH: f64 = 2.0;
const OUTLINE_ALPHA_RATIO: f64 = 0.75 / 0.95;

#[derive(Default)]
pub struct Trail {
    pub settings: Settings,
    pub preset: Preset,
    pub dark: bool,
    color_epoch: Option<Instant>,
    points: VecDeque<(NSPoint, Instant)>,
    last_position: Option<NSPoint>,
}

impl Trail {
    pub fn clear(&mut self) {
        self.points.clear();
        self.last_position = None;
    }

    pub fn sample(&mut self, p: NSPoint, now: Instant) {
        self.start_color_clock(now);
        let fade = Duration::from_millis(self.settings.fade_ms);
        while self
            .points
            .front()
            .is_some_and(|(_, at)| now.duration_since(*at) >= fade)
        {
            self.points.pop_front();
        }
        if self.last_position != Some(p) {
            self.points.push_back((p, now));
            self.last_position = Some(p);
        }
    }

    pub fn active(&self) -> bool {
        self.points.len() >= 3
    }

    /// Include the curve control points and stroke radius in the damaged area.
    pub fn bounds(&self) -> Option<NSRect> {
        if !self.active() {
            return None;
        }
        let (mut lo, mut hi) = (self.points[0].0, self.points[0].0);
        for i in 0..self.points.len() - 2 {
            for p in self.segment(i).0 {
                lo.x = lo.x.min(p.x);
                lo.y = lo.y.min(p.y);
                hi.x = hi.x.max(p.x);
                hi.y = hi.y.max(p.y);
            }
        }
        let pad = self.stroke_width() / 2.0 + 1.0;
        Some(NSRect::new(
            NSPoint::new(lo.x - pad, lo.y - pad),
            NSSize::new(hi.x - lo.x + 2.0 * pad, hi.y - lo.y + 2.0 * pad),
        ))
    }

    fn has_outline(&self) -> bool {
        self.preset == Preset::Custom && !self.settings.animated
    }

    fn stroke_width(&self) -> f64 {
        if self.has_outline() {
            self.settings.width + OUTLINE_EXTRA_WIDTH
        } else {
            self.settings.width
        }
    }

    pub(crate) fn start_color_clock(&mut self, now: Instant) {
        self.color_epoch.get_or_insert(now);
    }

    pub(crate) fn color_at_sample(&self, at: Instant) -> [f64; 3] {
        let elapsed = at.saturating_duration_since(self.color_epoch.unwrap_or(at));
        self.settings
            .color_at(self.dark, elapsed.as_millis() as u64)
    }

    // The GNOME renderer averages the three newest samples to place the
    // transparent tip. Earlier segments meet at their actual sample positions.
    fn segment(&self, i: usize) -> ([NSPoint; 4], Instant) {
        let before = self.points[i.saturating_sub(1)].0;
        let (start, at) = self.points[i];
        let (mut end, mut end_at) = self.points[i + 1];
        let (after, after_at) = self.points[i + 2];
        if i == self.points.len() - 3 {
            let mean = |a: f64, b: f64, c: f64| ((a + b + c) / 3.0 + 0.5).floor();
            end = NSPoint::new(mean(start.x, end.x, after.x), mean(start.y, end.y, after.y));
            let offset = mean(
                0.0,
                (end_at - at).as_millis() as f64,
                (after_at - at).as_millis() as f64,
            );
            end_at = at + Duration::from_millis(offset as u64);
        }
        let cp1 = NSPoint::new(
            start.x + (end.x - before.x) * 0.167,
            start.y + (end.y - before.y) * 0.167,
        );
        let cp2 = NSPoint::new(
            end.x - (after.x - start.x) * 0.167,
            end.y - (after.y - start.y) * 0.167,
        );
        ([start, cp1, cp2, end], end_at)
    }

    fn strength(&self, p: (NSPoint, Instant), next: (NSPoint, Instant), now: Instant) -> f64 {
        let age = now.saturating_duration_since(p.1).as_secs_f64() * 1000.0
            / self.settings.fade_ms as f64;
        let dt = next.1.saturating_duration_since(p.1).as_secs_f64();
        let speed = if dt == 0.0 {
            f64::INFINITY
        } else {
            (next.0.x - p.0.x).hypot(next.0.y - p.0.y) / (dt * 600.0 * self.settings.width)
        };
        (2.0 * age).min(1.0 - age).min(speed).max(0.0)
    }

    /// Draw in an unflipped view whose lower-left corner is at `origin` in screen space.
    pub fn draw(&self, origin: NSPoint, now: Instant) {
        if !self.active() {
            return;
        }
        let Some(graphics) = NSGraphicsContext::currentContext() else {
            return;
        };
        let cg = graphics.CGContext();
        // Apple's immutable, process-lifetime standard RGB color-space name.
        let Some(space) = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })) else {
            return;
        };
        let passes = if self.has_outline() {
            &[true, false][..]
        } else {
            &[false][..]
        };
        for &outline in passes {
            let width = if outline {
                self.stroke_width()
            } else {
                self.settings.width
            };
            let opacity = self.settings.opacity * if outline { OUTLINE_ALPHA_RATIO } else { 1.0 };
            for i in 0..self.points.len() - 2 {
                let (curve, end_at) = self.segment(i);
                let a = self.strength(self.points[i], (curve[3], end_at), now);
                let b = if i == self.points.len() - 3 {
                    0.0
                } else {
                    self.strength(self.points[i + 1], self.points[i + 2], now)
                };
                let color = |idx: usize| {
                    if outline {
                        [0.0; 3]
                    } else {
                        self.color_at_sample(self.points[idx].1)
                    }
                };
                let [r, g, blue] = color(i);
                let [r2, g2, blue2] = color(i + 1);
                let rgba = [r, g, blue, a * opacity, r2, g2, blue2, b * opacity];
                // Two RGBA stops in the supplied RGB color space. Quartz assigns
                // the default locations 0 and 1 when locations is null.
                let Some(gradient) = (unsafe {
                    CGGradient::with_color_components(
                        Some(&space),
                        rgba.as_ptr(),
                        std::ptr::null(),
                        2,
                    )
                }) else {
                    continue;
                };
                let [start, cp1, cp2, end] =
                    curve.map(|p| NSPoint::new(p.x - origin.x, p.y - origin.y));
                let ctx = Some(&*cg);
                CGContext::save_g_state(ctx);
                CGContext::begin_path(ctx);
                CGContext::move_to_point(ctx, start.x, start.y);
                CGContext::add_curve_to_point(ctx, cp1.x, cp1.y, cp2.x, cp2.y, end.x, end.y);
                CGContext::set_line_cap(ctx, CGLineCap::Butt);
                CGContext::set_line_width(ctx, width);
                CGContext::replace_path_with_stroked_path(ctx);
                CGContext::clip(ctx);
                CGContext::draw_linear_gradient(
                    ctx,
                    Some(&gradient),
                    start,
                    end,
                    CGGradientDrawingOptions::DrawsBeforeStartLocation
                        | CGGradientDrawingOptions::DrawsAfterEndLocation,
                );
                CGContext::restore_g_state(ctx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tip_averages_three_points_and_needs_three_samples() {
        let mut trail = Trail::default();
        let start = Instant::now();
        for (i, (x, y)) in [(0., 0.), (10., 10.), (30., 10.)].into_iter().enumerate() {
            trail.sample(
                NSPoint::new(x, y),
                start + Duration::from_millis(20 * i as u64),
            );
            assert_eq!(trail.active(), i == 2);
        }
        let (curve, end_at) = trail.segment(0);
        assert_eq!(curve[3], NSPoint::new(13., 7.));
        assert_eq!(end_at, start + Duration::from_millis(20));
        assert_eq!(curve[1], NSPoint::new(13. * 0.167, 7. * 0.167));
    }

    #[test]
    fn envelope_tracks_age_and_limits_opacity_at_slow_speed() {
        let trail = Trail::default();
        let start = Instant::now();
        let p = (NSPoint::new(0., 0.), start);
        let end = (NSPoint::new(100., 0.), start + Duration::from_millis(20));
        assert_eq!(trail.strength(p, end, start), 0.);
        assert_eq!(
            trail.strength(p, end, start + Duration::from_millis(50)),
            0.5
        );
        assert_eq!(
            trail.strength(p, end, start + Duration::from_millis(150)),
            0.25
        );
        let slow = (NSPoint::new(1., 0.), end.1);
        assert!(
            (trail.strength(p, slow, start + Duration::from_millis(50)) - 1. / 72.).abs() < 1e-8
        );
    }

    #[test]
    fn aurora_uses_capture_time_and_keeps_its_clock_after_idle() {
        let start = Instant::now();
        let mut trail = Trail {
            preset: Preset::Aurora,
            settings: Preset::Aurora.settings(Settings::default(), false),
            ..Trail::default()
        };
        trail.sample(NSPoint::new(0.0, 0.0), start);
        let first = trail.color_at_sample(start);
        let later = start + Duration::from_millis(500);
        trail.clear();
        trail.sample(NSPoint::new(2.0, 0.0), later);
        assert_ne!(trail.color_at_sample(later), first);
        assert_eq!(trail.color_at_sample(start), first);
        assert_eq!(trail.stroke_width(), trail.settings.width);
    }

    #[test]
    fn shorter_fade_expires_existing_samples() {
        let start = Instant::now();
        let mut trail = Trail::default();
        trail.settings.fade_ms = 1000;
        trail.sample(NSPoint::new(0.0, 0.0), start);
        let end = NSPoint::new(10.0, 10.0);
        trail.sample(end, start + Duration::from_millis(300));
        trail.sample(NSPoint::new(20., 10.), start + Duration::from_millis(320));
        assert!(trail.active());
        trail.settings.fade_ms = 100;
        trail.sample(end, start + Duration::from_millis(400));
        assert!(trail.bounds().is_none());
    }

    #[test]
    fn width_changes_damage_and_clear_preserves_style() {
        let mut trail = Trail::default();
        let start = Instant::now();
        trail.sample(NSPoint::new(0.0, 0.0), start);
        trail.sample(NSPoint::new(10.0, 0.0), start + Duration::from_millis(20));
        trail.sample(NSPoint::new(20., 0.), start + Duration::from_millis(40));
        let before = trail.bounds().unwrap();
        trail.settings.width += 8.0;
        let width = trail.settings.width;
        let after = trail.bounds().unwrap();
        assert_eq!(after.origin.y, before.origin.y - 4.0);
        assert_eq!(after.size.height, before.size.height + 8.0);
        trail.clear();
        assert!(trail.bounds().is_none());
        assert_eq!(trail.settings.width, width);
        assert!(trail.last_position.is_none());
    }
}
