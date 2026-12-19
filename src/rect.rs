//! Rectangles in whole pixels. Coordinates are `i32` because the virtual screen has negative coordinates when a monitor sits left of
//! or above the primary one. (The same type rustyfiles' `rf-core` has; HyperSnip does not depend on it.)

/// `right` and `bottom` are exclusive, like Win32's `RECT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self { left, top, right, bottom }
    }
    pub const fn width(&self) -> i32 {
        self.right - self.left
    }
    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }
    pub const fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }
    /// The smallest rectangle holding both (an empty one is ignored).
    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        Rect { left: self.left.min(o.left), top: self.top.min(o.top), right: self.right.max(o.right), bottom: self.bottom.max(o.bottom) }
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let r = Rect { left: self.left.max(o.left), top: self.top.max(o.top), right: self.right.min(o.right), bottom: self.bottom.min(o.bottom) };
        if r.is_empty() { Rect::default() } else { r }
    }
    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_basics_with_negative_origin() {
        let portrait = Rect::new(-1440, -560, 0, 2000);
        let landscape = Rect::new(0, 0, 1920, 1080);
        let v = portrait.union(&landscape);
        assert_eq!(v, Rect::new(-1440, -560, 1920, 2000));
        assert_eq!((v.width(), v.height()), (3360, 2560));
        assert!(v.contains(-1440, -560) && !v.contains(1920, 0));
        assert_eq!(portrait.intersect(&landscape), Rect::default(), "touching edges do not overlap");
        assert_eq!(Rect::default().union(&landscape), landscape);
    }
}
