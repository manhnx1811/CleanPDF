//! Plain page geometry. PDF points, origin at the top left, y grows downwards.
use mupdf::{Matrix, Point};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    pub const fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Self { x0, y0, x1, y1 }
    }
    pub fn width(&self) -> f32 {
        (self.x1 - self.x0).max(0.)
    }
    pub fn height(&self) -> f32 {
        (self.y1 - self.y0).max(0.)
    }
    pub fn area(&self) -> f32 {
        self.width() * self.height()
    }
    pub fn is_empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }
    pub fn intersect(&self, o: &Self) -> Self {
        Self::new(
            self.x0.max(o.x0),
            self.y0.max(o.y0),
            self.x1.min(o.x1),
            self.y1.min(o.y1),
        )
    }
    pub fn intersects(&self, o: &Self) -> bool {
        !self.intersect(o).is_empty()
    }
    pub fn union(&self, o: &Self) -> Self {
        Self::new(
            self.x0.min(o.x0),
            self.y0.min(o.y0),
            self.x1.max(o.x1),
            self.y1.max(o.y1),
        )
    }
    /// Smallest rectangle around every item, or `None` when there are none.
    pub fn around(items: impl IntoIterator<Item = Self>) -> Option<Self> {
        items.into_iter().reduce(|a, b| a.union(&b))
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.x0 <= x && x < self.x1 && self.y0 <= y && y < self.y1
    }
    pub fn encloses(&self, o: &Self) -> bool {
        self.x0 <= o.x0 && self.y0 <= o.y0 && self.x1 >= o.x1 && self.y1 >= o.y1
    }
    pub fn expand(&self, by: f32) -> Self {
        Self::new(self.x0 - by, self.y0 - by, self.x1 + by, self.y1 + by)
    }
    pub fn scale(&self, x: f32, y: f32) -> Self {
        Self::new(self.x0 * x, self.y0 * y, self.x1 * x, self.y1 * y)
    }
    /// Largest distance between matching edges.
    pub fn distance(&self, o: &Self) -> f32 {
        self.edges()
            .iter()
            .zip(o.edges())
            .map(|(a, b)| (a - b).abs())
            .fold(0., f32::max)
    }
    pub fn edges(&self) -> [f32; 4] {
        [self.x0, self.y0, self.x1, self.y1]
    }
    pub fn transform(&self, m: &Matrix) -> Self {
        let (ax, ay) = apply(m, self.x0, self.y0);
        let (bx, by) = apply(m, self.x1, self.y1);
        let (cx, cy) = apply(m, self.x0, self.y1);
        let (dx, dy) = apply(m, self.x1, self.y0);
        Self::new(
            ax.min(bx).min(cx).min(dx),
            ay.min(by).min(cy).min(dy),
            ax.max(bx).max(cx).max(dx),
            ay.max(by).max(cy).max(dy),
        )
    }
}

impl From<mupdf::Rect> for Rect {
    fn from(r: mupdf::Rect) -> Self {
        Self::new(r.x0, r.y0, r.x1, r.y1)
    }
}
impl From<Rect> for mupdf::Rect {
    fn from(r: Rect) -> Self {
        Self::new(r.x0, r.y0, r.x1, r.y1)
    }
}
impl From<[f32; 4]> for Rect {
    fn from([x0, y0, x1, y1]: [f32; 4]) -> Self {
        Self::new(x0, y0, x1, y1)
    }
}

pub fn apply(m: &Matrix, x: f32, y: f32) -> (f32, f32) {
    (m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f)
}

pub fn point(m: &Matrix, x: f32, y: f32) -> Point {
    let (x, y) = apply(m, x, y);
    Point::new(x, y)
}

/// Result of applying `a` first, then `b`.
pub fn concat(a: &Matrix, b: &Matrix) -> Matrix {
    Matrix::new(
        a.a * b.a + a.b * b.c,
        a.a * b.b + a.b * b.d,
        a.c * b.a + a.d * b.c,
        a.c * b.b + a.d * b.d,
        a.e * b.a + a.f * b.c + b.e,
        a.e * b.b + a.f * b.d + b.f,
    )
}

/// Maps unrotated page coordinates (`width` × `height`) to the displayed page.
pub fn rotation_matrix(degrees: i32, width: f32, height: f32) -> Matrix {
    match degrees.rem_euclid(360) {
        90 => Matrix::new(0., 1., -1., 0., height, 0.),
        180 => Matrix::new(-1., 0., 0., -1., width, height),
        270 => Matrix::new(0., -1., 1., 0., 0., width),
        _ => Matrix::new(1., 0., 0., 1., 0., 0.),
    }
}

/// Inverse of [`rotation_matrix`].
pub fn derotation_matrix(degrees: i32, width: f32, height: f32) -> Matrix {
    match degrees.rem_euclid(360) {
        90 => Matrix::new(0., -1., 1., 0., 0., height),
        180 => Matrix::new(-1., 0., 0., -1., width, height),
        270 => Matrix::new(0., 1., -1., 0., width, 0.),
        _ => Matrix::new(1., 0., 0., 1., 0., 0.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_round_trips() {
        let r = Rect::new(10., 20., 40., 80.);
        for degrees in [0, 90, 180, 270, -90, 450] {
            let turned = r.transform(&rotation_matrix(degrees, 200., 300.));
            let back = turned.transform(&derotation_matrix(degrees, 200., 300.));
            assert!(back.distance(&r) < 0.001, "{degrees}");
        }
        let top_left = Rect::new(0., 0., 1., 1.).transform(&rotation_matrix(90, 200., 300.));
        assert_eq!(top_left, Rect::new(299., 0., 300., 1.));
    }
}
