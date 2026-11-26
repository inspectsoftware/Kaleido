//! Where things go in the main window, as variant F lays it out
//! (`prototype/redesign/variant-f.html`): the top cluster along the top, a page's
//! three columns under it, the control bar docked under the centre column, and
//! the corner stats under the side columns.
use crate::state::Page;
use eframe::egui::*;

/// The window the layout is drawn for, in points. The window zooms it to fit
/// (`zoom_for` in `main.rs`), one factor for every page.
pub const DESIGN: Vec2 = vec2(1440.0, 900.0);
/// From the window's edges to the trays.
pub const MARGIN: f32 = 24.0;
/// From the window's top to the columns: the top cluster is above.
pub const TOP: f32 = 72.0;
/// Between two columns.
pub const GAP: f32 = 20.0;
/// The width of each side column.
pub const SIDE: f32 = 300.0;
/// Under the centre column, the control bar; under the side columns, the corner stats.
pub const UNDER: f32 = 124.0;
/// Under the centre column of Home and Settings while the controls are popped out:
/// only the chip that says so is there.
const UNDER_POPPED: f32 = 66.0;

/// A page's body: three columns, the left and right 300 points wide and the centre
/// taking the rest, `GAP` apart. A page draws only inside them; every column runs
/// from under the top cluster to its own bottom, which `body` sets per page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    pub left: Rect,
    pub centre: Rect,
    pub right: Rect,
}

impl Body {
    /// All three columns as one, down to the highest of their bottoms, for a page
    /// laid out across them.
    pub fn whole(&self) -> Rect {
        let bottom = self.left.bottom().min(self.centre.bottom()).min(self.right.bottom());
        Rect::from_min_max(self.left.min, pos2(self.right.right(), bottom))
    }
}

/// The body of `page` in a window of `window`. Home has no corner stats, so its
/// side columns run down to the margin; the centre column always stops above the
/// control bar, or above the chip that stands for it when it is `popped` out.
pub fn body(window: Rect, page: Page, popped: bool) -> Body {
    let top = window.top() + TOP;
    let side_bottom = window.bottom() - if page == Page::Home { MARGIN } else { UNDER };
    let centre_bottom = window.bottom() - if popped && matches!(page, Page::Home | Page::Settings) { UNDER_POPPED } else { UNDER };
    let left = Rect::from_min_max(pos2(window.left() + MARGIN, top), pos2(window.left() + MARGIN + SIDE, side_bottom));
    let right = Rect::from_min_max(pos2(window.right() - MARGIN - SIDE, top), pos2(window.right() - MARGIN, side_bottom));
    let centre = Rect::from_min_max(pos2(left.right() + GAP, top), pos2(right.left() - GAP, centre_bottom));
    Body { left, centre, right }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_columns_are_f_s() {
        let window = Rect::from_min_size(Pos2::ZERO, DESIGN);
        let studio = body(window, Page::Studio, false);
        assert_eq!(studio.left, Rect::from_min_max(pos2(24.0, 72.0), pos2(324.0, 776.0)));
        assert_eq!(studio.centre.width(), 752.0, "the centre is as wide as F's control bar");
        assert_eq!(studio.right.right(), 1416.0);
        assert_eq!(studio.whole(), Rect::from_min_max(pos2(24.0, 72.0), pos2(1416.0, 776.0)));
        let home = body(window, Page::Home, false);
        assert_eq!((home.left.bottom(), home.centre.bottom()), (876.0, 776.0));
        assert_eq!(home.whole().bottom(), 776.0, "the whole never reaches under the control bar");
        assert_eq!(body(window, Page::Settings, true).centre.bottom(), 834.0);
        assert_eq!(body(window, Page::Library, true).centre.bottom(), 776.0);
    }
}
