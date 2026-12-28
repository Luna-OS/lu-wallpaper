//! Rectangles in virtual desktop coordinates and the "is this monitor covered?" question.

use serde::{Deserialize, Serialize};

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub const fn from_ltrb(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            x: left,
            y: top,
            w: right - left,
            h: bottom - top,
        }
    }

    pub const fn right(&self) -> i32 {
        self.x + self.w
    }

    pub const fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub const fn area(&self) -> i64 {
        if self.is_empty() {
            0
        } else {
            self.w as i64 * self.h as i64
        }
    }

    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    pub fn intersect(&self, other: &Rect) -> Option<Rect> {
        let r = Rect::from_ltrb(
            self.x.max(other.x),
            self.y.max(other.y),
            self.right().min(other.right()),
            self.bottom().min(other.bottom()),
        );
        (!r.is_empty()).then_some(r)
    }

    /// Smallest rectangle containing both.
    pub fn union(&self, other: &Rect) -> Rect {
        Rect::from_ltrb(
            self.x.min(other.x),
            self.y.min(other.y),
            self.right().max(other.right()),
            self.bottom().max(other.bottom()),
        )
    }

    pub const fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }

    /// Pushes the (up to four) pieces of `self` that are not covered by `hole` into `out`.
    fn subtract_into(&self, hole: &Rect, out: &mut Vec<Rect>) {
        let Some(cut) = self.intersect(hole) else {
            out.push(*self);
            return;
        };
        let pieces = [
            Rect::from_ltrb(self.x, self.y, self.right(), cut.y),
            Rect::from_ltrb(self.x, cut.bottom(), self.right(), self.bottom()),
            Rect::from_ltrb(self.x, cut.y, cut.x, cut.bottom()),
            Rect::from_ltrb(cut.right(), cut.y, self.right(), cut.bottom()),
        ];
        out.extend(pieces.into_iter().filter(|p| !p.is_empty()));
    }
}

/// Bounding box of all rectangles.
pub fn bounding_box<'a>(rects: impl IntoIterator<Item = &'a Rect>) -> Rect {
    let mut iter = rects.into_iter();
    let first = iter.next().copied().unwrap_or_default();
    iter.fold(first, |acc, r| acc.union(r))
}

/// Exact number of pixels of `target` that none of `windows` covers.
///
/// Stops early once everything is covered, which is the common case (one maximised window).
pub fn uncovered_area(target: Rect, windows: &[Rect]) -> i64 {
    let mut free = vec![target];
    let mut next = Vec::with_capacity(4);
    for window in windows {
        for piece in &free {
            piece.subtract_into(window, &mut next);
        }
        std::mem::swap(&mut free, &mut next);
        next.clear();
        if free.is_empty() {
            return 0;
        }
    }
    free.iter().map(Rect::area).sum()
}

/// True if at most `tolerance` (0.0 - 1.0) of `target` is still visible.
pub fn is_covered(target: Rect, windows: &[Rect], tolerance: f64) -> bool {
    !target.is_empty() && uncovered_area(target, windows) as f64 <= target.area() as f64 * tolerance
}

#[cfg(test)]
mod tests {
    use super::*;

    const FHD: Rect = Rect::new(0, 0, 1920, 1080);

    #[test]
    fn nothing_covers_an_empty_desktop() {
        assert_eq!(uncovered_area(FHD, &[]), FHD.area());
        assert!(!is_covered(FHD, &[], 0.05));
    }

    #[test]
    fn maximised_window_covers_everything() {
        // Maximised windows stick out by their invisible border.
        assert_eq!(uncovered_area(FHD, &[Rect::new(-8, -8, 1936, 1096)]), 0);
    }

    #[test]
    fn two_snapped_windows_cover_together() {
        let windows = [Rect::new(0, 0, 960, 1080), Rect::new(960, 0, 960, 1080)];
        assert_eq!(uncovered_area(FHD, &windows), 0);
        assert!(!is_covered(FHD, &windows[..1], 0.05));
    }

    #[test]
    fn overlapping_windows_are_not_counted_twice() {
        let windows = [Rect::new(0, 0, 1000, 1080), Rect::new(500, 0, 1000, 1080)];
        assert_eq!(uncovered_area(FHD, &windows), 420 * 1080);
    }

    #[test]
    fn hole_in_the_middle_leaves_a_frame() {
        assert_eq!(
            uncovered_area(Rect::new(0, 0, 10, 10), &[Rect::new(3, 3, 4, 4)]),
            100 - 16
        );
    }

    #[test]
    fn matches_brute_force() {
        // Small xorshift so the test is reproducible without a dependency.
        let mut seed = 0x2545_f491_u32;
        let mut rnd = |max: i32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed % max as u32) as i32
        };
        let target = Rect::new(-7, 3, 40, 30);
        for _ in 0..200 {
            let windows: Vec<Rect> = (0..6)
                .map(|_| Rect::new(rnd(50) - 12, rnd(40) - 5, rnd(25), rnd(25)))
                .collect();
            let brute = (target.y..target.bottom())
                .flat_map(|y| (target.x..target.right()).map(move |x| (x, y)))
                .filter(|&(x, y)| !windows.iter().any(|w| w.contains(x, y)))
                .count() as i64;
            assert_eq!(uncovered_area(target, &windows), brute, "{windows:?}");
        }
    }
}
