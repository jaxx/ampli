//! Docking: windows snap to each other and to the screen edges while being moved, and
//! windows touching the main window move with it.

use ampli_skin::Rect;

/// Distance in physical pixels within which edges snap together.
pub const SNAP_DISTANCE: i32 = 10;

fn right(r: Rect) -> i32 {
    r.x + r.w
}

fn bottom(r: Rect) -> i32 {
    r.y + r.h
}

/// Whether two ranges overlap or come within `slack` of each other.
fn near_range(a0: i32, a1: i32, b0: i32, b1: i32, slack: i32) -> bool {
    a0 <= b1 + slack && b0 <= a1 + slack
}

/// Of two candidate corrections, the smaller one that is within `limit`.
fn better(current: Option<i32>, candidate: i32, limit: i32) -> Option<i32> {
    if candidate.abs() > limit {
        return current;
    }
    match current {
        Some(c) if c.abs() <= candidate.abs() => Some(c),
        _ => Some(candidate),
    }
}

/// Whether enough of a window's top strip (where it is grabbed to move it) is on one of
/// `screens` to grab it: at least 40 by 10 pixels, or the whole window if it is smaller.
pub fn reachable(r: Rect, screens: &[Rect]) -> bool {
    let (need_w, need_h) = (r.w.min(40), r.h.min(10));
    screens.iter().any(|s| {
        let w = right(r).min(right(*s)) - r.x.max(s.x);
        let h = (r.y + need_h).min(bottom(*s)) - r.y.max(s.y);
        w >= need_w && h >= need_h
    })
}

/// Where a window that was saved off every screen (a screen since unplugged, or a position
/// that went wrong) should start instead: near the top left of the first screen. `None` when
/// it can stay.
pub fn back_on_screen(r: Rect, screens: &[Rect]) -> Option<(i32, i32)> {
    if screens.is_empty() || reachable(r, screens) {
        return None;
    }
    let s = screens[0];
    Some((s.x + 100.min(s.w / 8), s.y + 100.min(s.h / 8)))
}

/// How far to move a group of windows (`moving`, at their proposed positions) so that an
/// edge lines up with a nearby edge of another window (`others`) or of the screen.
pub fn snap(moving: &[Rect], others: &[Rect], screen: Option<Rect>, distance: i32) -> (i32, i32) {
    let mut dx: Option<i32> = None;
    let mut dy: Option<i32> = None;
    for &m in moving {
        for &o in others {
            // Side by side: needs vertical overlap. Edge alignment: needs to be stacked.
            if near_range(m.y, bottom(m), o.y, bottom(o), distance) {
                for c in [
                    right(o) - m.x,
                    o.x - right(m),
                    o.x - m.x,
                    right(o) - right(m),
                ] {
                    dx = better(dx, c, distance);
                }
            }
            if near_range(m.x, right(m), o.x, right(o), distance) {
                for c in [
                    bottom(o) - m.y,
                    o.y - bottom(m),
                    o.y - m.y,
                    bottom(o) - bottom(m),
                ] {
                    dy = better(dy, c, distance);
                }
            }
        }
        if let Some(s) = screen {
            for c in [s.x - m.x, right(s) - right(m)] {
                dx = better(dx, c, distance);
            }
            for c in [s.y - m.y, bottom(s) - bottom(m)] {
                dy = better(dy, c, distance);
            }
        }
    }
    (dx.unwrap_or(0), dy.unwrap_or(0))
}

/// Whether two windows touch along an edge.
pub fn touching(a: Rect, b: Rect) -> bool {
    let overlap_x = a.x < right(b) && b.x < right(a);
    let overlap_y = a.y < bottom(b) && b.y < bottom(a);
    ((right(a) == b.x || right(b) == a.x) && overlap_y)
        || ((bottom(a) == b.y || bottom(b) == a.y) && overlap_x)
}

/// Indices of the windows connected to `root` through touching edges (including `root`).
pub fn docked_group(rects: &[Rect], root: usize) -> Vec<usize> {
    let mut group = vec![root];
    let mut i = 0;
    while i < group.len() {
        let current = rects[group[i]];
        for (j, &r) in rects.iter().enumerate() {
            if !group.contains(&j) && touching(current, r) {
                group.push(j);
            }
        }
        i += 1;
    }
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_off_every_screen_come_back() {
        let screens = [Rect::new(0, 0, 1920, 1080), Rect::new(1920, 0, 1280, 1024)];
        let at = |x, y| Rect::new(x, y, 275, 116);
        assert!(reachable(at(100, 100), &screens));
        assert!(reachable(at(2000, 900), &screens), "on the second screen");
        assert!(reachable(at(-200, 0), &screens), "partly off the left edge");
        assert!(
            !reachable(at(-260, 0), &screens),
            "only 15 pixels left on screen"
        );
        assert!(
            !reachable(at(100, 1075), &screens),
            "title strip below the screen"
        );
        assert!(
            !reachable(at(100, -50), &screens),
            "title strip above the screen"
        );
        assert_eq!(back_on_screen(at(100, 100), &screens), None);
        // What a broken drag saved, and what a minimized window reports on Windows.
        assert_eq!(back_on_screen(at(6603, 6603), &screens), Some((100, 100)));
        assert_eq!(
            back_on_screen(at(-32000, -32000), &screens),
            Some((100, 100))
        );
        // No screens known: leave it.
        assert_eq!(back_on_screen(at(6603, 6603), &[]), None);
    }

    #[test]
    fn snaps_below_and_aligns_left_edges() {
        let main = Rect::new(100, 100, 275, 116);
        // Dragged to slightly below and right of the main window's bottom-left corner.
        let eq = Rect::new(106, 220, 275, 116);
        assert_eq!(snap(&[eq], &[main], None, SNAP_DISTANCE), (-6, -4));
    }

    #[test]
    fn far_windows_do_not_snap_but_screen_edges_do() {
        let main = Rect::new(100, 100, 275, 116);
        let pl = Rect::new(600, 500, 275, 116);
        assert_eq!(snap(&[pl], &[main], None, SNAP_DISTANCE), (0, 0));
        let screen = Rect::new(0, 0, 880, 1000);
        assert_eq!(snap(&[pl], &[main], Some(screen), SNAP_DISTANCE), (5, 0));
    }

    #[test]
    fn group_follows_touching_chain() {
        let rects = [
            Rect::new(0, 0, 275, 116),   // main
            Rect::new(0, 116, 275, 116), // eq below main
            Rect::new(0, 232, 275, 200), // playlist below eq
            Rect::new(500, 0, 275, 116), // elsewhere
        ];
        let mut g = docked_group(&rects, 0);
        g.sort_unstable();
        assert_eq!(g, vec![0, 1, 2]);
        assert_eq!(docked_group(&rects, 3), vec![3]);
        // Corners only touching don't dock.
        assert!(!touching(
            Rect::new(0, 0, 10, 10),
            Rect::new(10, 10, 10, 10)
        ));
    }
}
