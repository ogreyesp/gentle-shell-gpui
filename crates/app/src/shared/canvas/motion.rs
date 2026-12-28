//! A canvas' view easing to where a fit or a zoom button takes it.

use std::time::{Duration, Instant};

use gpui_kit::{Point, point};

/// How long a fit or a zoom button takes.
const VIEW: Duration = Duration::from_millis(260);
/// The frame pace while something tweens.
pub const TWEEN_FRAME: Duration = Duration::from_millis(16);

pub fn ease_out(t: f32) -> f32 {
    1. - (1. - t.clamp(0., 1.)).powi(3)
}

/// How much of `length` went by since `start`, 0..=1.
pub fn fraction(start: Instant, length: Duration, now: Instant) -> f32 {
    (now.saturating_duration_since(start).as_secs_f32() / length.as_secs_f32()).min(1.)
}

/// A fit or zoom button easing the viewport.
pub struct ViewTween {
    start: Instant,
    from: (Point<f32>, f32),
    to: (Point<f32>, f32),
}

impl ViewTween {
    pub fn new(from: (Point<f32>, f32), to: (Point<f32>, f32), now: Instant) -> Self {
        Self {
            start: now,
            from,
            to,
        }
    }

    pub fn target(&self) -> (Point<f32>, f32) {
        self.to
    }

    /// The pan and zoom at `now`, and whether it's over.
    pub fn at(&self, now: Instant) -> ((Point<f32>, f32), bool) {
        let t = fraction(self.start, VIEW, now);
        let e = ease_out(t);
        let mix = |a: f32, b: f32| a + (b - a) * e;
        let pan = point(
            mix(self.from.0.x, self.to.0.x),
            mix(self.from.0.y, self.to.0.y),
        );
        ((pan, mix(self.from.1, self.to.1)), t >= 1.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_tween_ends_on_its_target() {
        let now = Instant::now();
        let tween = ViewTween::new((point(0., 0.), 1.), (point(100., -50.), 2.), now);
        assert_eq!(tween.at(now), ((point(0., 0.), 1.), false));
        let (end, done) = tween.at(now + VIEW);
        assert!(done);
        assert_eq!(end, tween.target());
    }
}
