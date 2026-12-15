use super::Pad;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

impl Dir {
    pub fn from_pad(pad: Pad) -> Option<Self> {
        match pad {
            Pad::Left => Some(Self::Left),
            Pad::Right => Some(Self::Right),
            Pad::Up => Some(Self::Up),
            Pad::Down => Some(Self::Down),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    fn centre(&self) -> (f32, f32) {
        (self.x + self.w / 2., self.y + self.h / 2.)
    }
}

/// How much a step sideways costs against a step along the move: a tile a little further straight ahead wins over a nearer one off to the side.
const SIDE_WEIGHT: f32 = 1.6;
/// Rectangles that touch are not overlapping.
const EPS: f32 = 1e-3;

/// The rectangle to move to from `rects[from]` in `dir`: among those that lie wholly beyond its edge, the one with the least `along + 1.6 * across` between the centres.
pub fn nearest(rects: &[Rect], from: usize, dir: Dir) -> Option<usize> {
    let cur = rects.get(from)?;
    let (cx, cy) = cur.centre();
    let mut best: Option<(usize, f32)> = None;
    for (i, t) in rects.iter().enumerate() {
        if i == from {
            continue;
        }
        let beyond = match dir {
            Dir::Left => t.x + t.w <= cur.x + EPS,
            Dir::Right => t.x >= cur.x + cur.w - EPS,
            Dir::Up => t.y + t.h <= cur.y + EPS,
            Dir::Down => t.y >= cur.y + cur.h - EPS,
        };
        if !beyond {
            continue;
        }
        let (tx, ty) = t.centre();
        let (dx, dy) = (tx - cx, ty - cy);
        let (along, across) = match dir {
            Dir::Left => (-dx, dy.abs()),
            Dir::Right => (dx, dy.abs()),
            Dir::Up => (-dy, dx.abs()),
            Dir::Down => (dy, dx.abs()),
        };
        let score = along + across * SIDE_WEIGHT;
        if best.is_none_or(|(_, s)| score < s - EPS) {
            best = Some((i, score));
        }
    }
    best.map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mosaic() -> Vec<Rect> {
        vec![
            Rect::new(0., 0., 1., 1.), // 0
            Rect::new(1., 0., 1., 1.), // 1
            Rect::new(0., 1., 1., 1.), // 2
            Rect::new(1., 1., 1., 1.), // 3
            Rect::new(2., 0., 1., 2.), // 4: tall, beside 1 and 3
        ]
    }

    #[test]
    fn nearest_on_the_mosaic() {
        let r = mosaic();
        for (from, dir, want) in [
            (0, Dir::Right, Some(1)),
            (0, Dir::Down, Some(2)),
            (3, Dir::Left, Some(2)),
            (3, Dir::Up, Some(1)),
            (0, Dir::Left, None),
            (0, Dir::Up, None),
            (4, Dir::Right, None),
            (2, Dir::Down, None),
            (1, Dir::Right, Some(4)),
            (3, Dir::Right, Some(4)),
            (4, Dir::Left, Some(1)),
            (9, Dir::Left, None),
        ] {
            assert_eq!(nearest(&r, from, dir), want, "{from} {dir:?}");
        }
        assert_eq!(nearest(&[], 0, Dir::Left), None);
    }
}
