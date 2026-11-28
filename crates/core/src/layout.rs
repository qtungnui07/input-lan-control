//! Screen geometry: monitors, where each peer sits, and coordinate mapping
//! between machines with different resolutions / DPI.

use serde::{Deserialize, Serialize};

/// Rectangle in virtual-desktop pixels; `right`/`bottom` are exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
    pub fn center(&self) -> (i32, i32) {
        (self.left + self.width() / 2, self.top + self.height() / 2)
    }
    pub fn clamp(&self, x: i32, y: i32) -> (i32, i32) {
        (
            x.clamp(self.left, self.right - 1),
            y.clamp(self.top, self.bottom - 1),
        )
    }
}

/// One monitor as reported by a machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Monitor {
    pub rect: Rect,
    /// Effective DPI (96 = 100 %).
    pub dpi: u32,
    pub primary: bool,
}

/// Where a peer sits relative to this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    pub fn opposite(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
            Side::Top => Side::Bottom,
            Side::Bottom => Side::Top,
        }
    }
    pub const ALL: [Side; 4] = [Side::Left, Side::Right, Side::Top, Side::Bottom];
}

/// Bounding box of a set of monitors. Empty input gives a 1×1 rect at 0,0.
pub fn bounds(rects: &[Rect]) -> Rect {
    let mut it = rects.iter();
    let Some(first) = it.next() else {
        return Rect::new(0, 0, 1, 1);
    };
    it.fold(*first, |a, r| Rect {
        left: a.left.min(r.left),
        top: a.top.min(r.top),
        right: a.right.max(r.right),
        bottom: a.bottom.max(r.bottom),
    })
}

/// Pixels kept between the cursor and an edge after crossing, so the cursor
/// does not immediately bounce back.
pub const EDGE_INSET: i32 = 3;

fn scale(v: i32, from_start: i32, from_len: i32, to_start: i32, to_len: i32) -> i32 {
    if from_len <= 1 {
        return to_start + to_len / 2;
    }
    let t = (v - from_start).clamp(0, from_len - 1) as i64;
    let mapped = to_start as i64 + t * (to_len as i64 - 1) / (from_len as i64 - 1);
    mapped as i32
}

/// Which outer edge of the local desktop the point is pushing against, if
/// any. Only edges on the bounding box count, so the seam between two local
/// monitors never triggers a switch.
pub fn edge_hit(monitors: &[Rect], x: i32, y: i32) -> Option<Side> {
    let b = bounds(monitors);
    for m in monitors {
        let in_rows = y >= m.top && y < m.bottom;
        let in_cols = x >= m.left && x < m.right;
        if in_rows && m.right == b.right && x >= m.right - 1 && x >= m.left {
            return Some(Side::Right);
        }
        if in_rows && m.left == b.left && x <= m.left && x < m.right {
            return Some(Side::Left);
        }
        if in_cols && m.top == b.top && y <= m.top && y < m.bottom {
            return Some(Side::Top);
        }
        if in_cols && m.bottom == b.bottom && y >= m.bottom - 1 && y >= m.top {
            return Some(Side::Bottom);
        }
    }
    None
}

/// Is (`x`, `y`) within `size` pixels of a corner of the monitor it is on?
/// The point is clamped onto the desktop first, since the hook may report
/// a position just past the edge.
pub fn in_corner(monitors: &[Rect], x: i32, y: i32, size: i32) -> bool {
    if size <= 0 || monitors.is_empty() {
        return false;
    }
    let (x, y) = bounds(monitors).clamp(x, y);
    let Some(m) = monitors
        .iter()
        .find(|m| x >= m.left && x < m.right && y >= m.top && y < m.bottom)
    else {
        return false;
    };
    let near_x = x - m.left < size || m.right - 1 - x < size;
    let near_y = y - m.top < size || m.bottom - 1 - y < size;
    near_x && near_y
}

/// Point where the cursor appears on a peer sitting at `side` of us, given
/// that it left our desktop `local` at (`x`, `y`).
pub fn entry_point(side: Side, local: Rect, remote: Rect, x: i32, y: i32) -> (i32, i32) {
    match side {
        Side::Right => (
            remote.left + EDGE_INSET,
            scale(y, local.top, local.height(), remote.top, remote.height()),
        ),
        Side::Left => (
            remote.right - 1 - EDGE_INSET,
            scale(y, local.top, local.height(), remote.top, remote.height()),
        ),
        Side::Bottom => (
            scale(x, local.left, local.width(), remote.left, remote.width()),
            remote.top + EDGE_INSET,
        ),
        Side::Top => (
            scale(x, local.left, local.width(), remote.left, remote.width()),
            remote.bottom - 1 - EDGE_INSET,
        ),
    }
}

/// If moving the remote cursor to (`nx`, `ny`) leaves the peer (sitting at
/// `side` of us) back towards us, return where the cursor re-appears locally.
pub fn exit_point(side: Side, local: Rect, remote: Rect, nx: i32, ny: i32) -> Option<(i32, i32)> {
    match side {
        Side::Right if nx < remote.left => Some((
            local.right - 1 - EDGE_INSET,
            scale(ny, remote.top, remote.height(), local.top, local.height()),
        )),
        Side::Left if nx >= remote.right => Some((
            local.left + EDGE_INSET,
            scale(ny, remote.top, remote.height(), local.top, local.height()),
        )),
        Side::Bottom if ny < remote.top => Some((
            scale(nx, remote.left, remote.width(), local.left, local.width()),
            local.bottom - 1 - EDGE_INSET,
        )),
        Side::Top if ny >= remote.bottom => Some((
            scale(nx, remote.left, remote.width(), local.left, local.width()),
            local.top + EDGE_INSET,
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners() {
        let two = [Rect::new(0, 0, 1920, 1080), Rect::new(1920, 0, 3840, 1080)];
        assert!(in_corner(&two, 3839, 0, 30));
        assert!(in_corner(&two, 3845, 1079, 30), "past the edge is clamped");
        assert!(!in_corner(&two, 3839, 500, 30));
        assert!(in_corner(&two, 1919, 5, 30), "each monitor has corners");
        assert!(!in_corner(&two, 3839, 0, 0), "off");
    }

    const FHD: Rect = Rect::new(0, 0, 1920, 1080);
    const QHD: Rect = Rect::new(0, 0, 2560, 1440);

    #[test]
    fn bounding_box() {
        let b = bounds(&[FHD, Rect::new(1920, -200, 4480, 1240)]);
        assert_eq!(b, Rect::new(0, -200, 4480, 1240));
    }

    #[test]
    fn detects_outer_edges_only() {
        let left_mon = FHD;
        let right_mon = Rect::new(1920, 0, 3840, 1080);
        let mons = [left_mon, right_mon];
        assert_eq!(edge_hit(&mons, 3839, 500), Some(Side::Right));
        assert_eq!(edge_hit(&mons, 3900, 500), Some(Side::Right)); // past the edge
        assert_eq!(edge_hit(&mons, 1919, 500), None); // seam between monitors
        assert_eq!(edge_hit(&mons, 0, 500), Some(Side::Left));
        assert_eq!(edge_hit(&mons, 500, 0), Some(Side::Top));
        assert_eq!(edge_hit(&mons, 2500, 1079), Some(Side::Bottom));
        assert_eq!(edge_hit(&mons, 960, 540), None);
    }

    #[test]
    fn uneven_monitors_use_their_own_edge() {
        // Right monitor is shorter; its bottom is not the bounding-box bottom.
        let mons = [FHD, Rect::new(1920, 0, 3200, 720)];
        assert_eq!(edge_hit(&mons, 2500, 719), None);
        assert_eq!(edge_hit(&mons, 500, 1079), Some(Side::Bottom));
    }

    #[test]
    fn maps_between_resolutions_proportionally() {
        // Leaving a 1080p screen at the right, halfway down → enters a
        // 1440p screen at its left edge, halfway down.
        let (x, y) = entry_point(Side::Right, FHD, QHD, 1919, 540);
        assert_eq!(x, EDGE_INSET);
        assert!((y - 720).abs() <= 1, "y = {y}");
        let (x, y) = entry_point(Side::Left, FHD, QHD, 0, 0);
        assert_eq!((x, y), (2560 - 1 - EDGE_INSET, 0));
        let (x, y) = entry_point(Side::Bottom, FHD, QHD, 1919, 1079);
        assert_eq!((x, y), (2559, EDGE_INSET));
    }

    #[test]
    fn exit_only_through_the_facing_edge() {
        // Peer on our right: leaving through its LEFT edge comes back.
        assert_eq!(
            exit_point(Side::Right, FHD, QHD, -1, 1439),
            Some((1920 - 1 - EDGE_INSET, 1079))
        );
        assert_eq!(exit_point(Side::Right, FHD, QHD, 2600, 100), None);
        assert_eq!(exit_point(Side::Right, FHD, QHD, 100, -5), None);
        // Peer on top: leaving through its bottom edge comes back.
        assert!(exit_point(Side::Top, FHD, QHD, 10, 1440).is_some());
    }

    #[test]
    fn round_trip_keeps_relative_position() {
        let (rx, ry) = entry_point(Side::Right, FHD, QHD, 1919, 270);
        let (lx, ly) = exit_point(Side::Right, FHD, QHD, rx - EDGE_INSET - 1, ry).unwrap();
        assert_eq!(lx, 1920 - 1 - EDGE_INSET);
        assert!((ly - 270).abs() <= 1);
    }
}
