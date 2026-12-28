//! How a source image is placed on a monitor.

use crate::{Rect, i18n::tr};
use serde::{Deserialize, Serialize};

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scaler {
    /// Original size, centred.
    None,
    /// Stretch to the monitor, ignores the aspect ratio.
    Stretch,
    /// Whole image visible, black bars.
    Contain,
    /// Fills the monitor, cuts off what does not fit.
    #[default]
    Cover,
}

impl Scaler {
    pub const ALL: [Scaler; 4] = [
        Scaler::None,
        Scaler::Stretch,
        Scaler::Contain,
        Scaler::Cover,
    ];

    /// Index used by the `scalerDropdown` control of Lively.
    pub fn from_index(index: i64) -> Option<Scaler> {
        usize::try_from(index)
            .ok()
            .and_then(|i| Self::ALL.get(i).copied())
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => tr("Originalgröße", "Original size"),
            Self::Stretch => tr("Strecken", "Stretch"),
            Self::Contain => tr("Einpassen", "Fit"),
            Self::Cover => tr("Ausfüllen", "Fill"),
        }
    }

    pub fn index(self) -> i64 {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(3) as i64
    }
}

/// Which part of the source (normalised 0..1) goes where on the target (pixels).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Placement {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub dst: Rect,
}

impl Placement {
    /// Whether the picture changes its shape by more than what rounding to whole pixels does.
    pub fn distorts(&self, src: (u32, u32)) -> bool {
        let w = f64::from(self.right - self.left) * f64::from(src.0);
        let h = f64::from(self.bottom - self.top) * f64::from(src.1);
        let (dw, dh) = (f64::from(self.dst.w), f64::from(self.dst.h));
        // Size on the target if the shape stayed the same.
        let scale = (dw / w).min(dh / h);
        dw - w * scale > 1.0 || dh - h * scale > 1.0
    }
}

pub fn place(src: (u32, u32), dst: (u32, u32), scaler: Scaler) -> Placement {
    let full = Placement {
        left: 0.0,
        top: 0.0,
        right: 1.0,
        bottom: 1.0,
        dst: Rect::new(0, 0, dst.0 as i32, dst.1 as i32),
    };
    if src.0 == 0 || src.1 == 0 || dst.0 == 0 || dst.1 == 0 {
        return full;
    }
    let (sw, sh) = (src.0 as f64, src.1 as f64);
    let (dw, dh) = (dst.0 as f64, dst.1 as f64);
    let scale = match scaler {
        Scaler::Stretch => return full,
        Scaler::None => 1.0,
        Scaler::Contain => (dw / sw).min(dh / sh),
        Scaler::Cover => (dw / sw).max(dh / sh),
    };
    // Visible fraction of the source per axis and the size it takes up on the target.
    let axis = |s: f64, d: f64| {
        let scaled = s * scale;
        let visible = (d / scaled).min(1.0);
        let size = scaled.min(d).round().max(1.0);
        (
            (1.0 - visible) / 2.0,
            (1.0 + visible) / 2.0,
            ((d - size) / 2.0).floor(),
            size,
        )
    };
    let (left, right, x, w) = axis(sw, dw);
    let (top, bottom, y, h) = axis(sh, dh);
    Placement {
        left: left as f32,
        top: top as f32,
        right: right as f32,
        bottom: bottom as f32,
        dst: Rect::new(x as i32, y as i32, w as i32, h as i32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_stretching_distorts() {
        // One screen, two next to each other, one on top of the other, and an odd size.
        for dst in [(1920, 1080), (3840, 1080), (1920, 2160), (1366, 768)] {
            for src in [(1920, 1080), (640, 480), (1080, 1920), (853, 480)] {
                for scaler in [Scaler::None, Scaler::Contain, Scaler::Cover] {
                    let p = place(src, dst, scaler);
                    assert!(!p.distorts(src), "{src:?} {dst:?} {scaler:?} {p:?}");
                }
            }
        }
        let stretched = |src, dst| place(src, dst, Scaler::Stretch).distorts(src);
        assert!(stretched((1920, 1080), (3840, 1080)));
        assert!(stretched((1920, 1080), (1920, 1200)));
        assert!(!stretched((1920, 1080), (1366, 768)));
    }

    #[test]
    fn same_aspect_ratio_is_always_full() {
        for scaler in [Scaler::Stretch, Scaler::Contain, Scaler::Cover] {
            let p = place((3840, 2160), (1920, 1080), scaler);
            assert_eq!((p.left, p.top, p.right, p.bottom), (0.0, 0.0, 1.0, 1.0));
            assert_eq!(p.dst, Rect::new(0, 0, 1920, 1080));
        }
    }

    #[test]
    fn cover_crops_the_long_side() {
        // 21:9 video on a 16:9 monitor loses left and right.
        let p = place((2560, 1080), (1920, 1080), Scaler::Cover);
        assert_eq!(p.dst, Rect::new(0, 0, 1920, 1080));
        assert_eq!((p.top, p.bottom), (0.0, 1.0));
        assert!((p.left - 0.125).abs() < 1e-6 && (p.right - 0.875).abs() < 1e-6);
    }

    #[test]
    fn contain_adds_bars() {
        let p = place((2560, 1080), (1920, 1080), Scaler::Contain);
        assert_eq!(p.dst, Rect::new(0, 135, 1920, 810));
        assert_eq!((p.left, p.right), (0.0, 1.0));
    }

    #[test]
    fn none_centres_small_and_crops_large() {
        assert_eq!(
            place((100, 50), (200, 200), Scaler::None).dst,
            Rect::new(50, 75, 100, 50)
        );
        let p = place((400, 200), (200, 200), Scaler::None);
        assert_eq!(p.dst, Rect::new(0, 0, 200, 200));
        assert_eq!((p.left, p.right), (0.25, 0.75));
    }

    #[test]
    fn index_matches_lively() {
        assert_eq!(Scaler::from_index(3), Some(Scaler::Cover));
        assert_eq!(Scaler::from_index(9), None);
        for s in Scaler::ALL {
            assert_eq!(Scaler::from_index(s.index()), Some(s));
        }
    }
}
