//! Where things go in the main window: the top bar along the top and a page's three
//! columns under it, each a column of cards in one bento grid.
use eframe::egui::*;

/// The window the layout is drawn for, in points. The window zooms it to fit
/// (`zoom_for` in `main.rs`), one factor for every page.
pub const DESIGN: Vec2 = vec2(1440.0, 900.0);
/// The top bar's height: the cards start under it.
pub const BAR: f32 = 44.0;
/// From the window's sides and bottom to the cards.
pub const MARGIN: f32 = 10.0;
/// Between two cards.
pub const GAP: f32 = 10.0;
/// The width of each side column.
pub const SIDE: f32 = 300.0;

/// A page's body: three columns, the left and right 300 points wide and the centre
/// taking the rest, `GAP` apart, from under the top bar to the margin. A page draws
/// only inside them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    pub left: Rect,
    pub centre: Rect,
    pub right: Rect,
}

/// The body of every page in a window of `window`.
pub fn body(window: Rect) -> Body {
    let (top, bottom) = (window.top() + BAR, window.bottom() - MARGIN);
    let left = Rect::from_min_max(pos2(window.left() + MARGIN, top), pos2(window.left() + MARGIN + SIDE, bottom));
    let right = Rect::from_min_max(pos2(window.right() - MARGIN - SIDE, top), pos2(window.right() - MARGIN, bottom));
    let centre = Rect::from_min_max(pos2(left.right() + GAP, top), pos2(right.left() - GAP, bottom));
    Body { left, centre, right }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_columns_are_one_grid_with_even_gaps() {
        let body = body(Rect::from_min_size(Pos2::ZERO, DESIGN));
        assert_eq!(body.left, Rect::from_min_max(pos2(10.0, 44.0), pos2(310.0, 890.0)));
        assert_eq!(body.centre, Rect::from_min_max(pos2(320.0, 44.0), pos2(1120.0, 890.0)));
        assert_eq!(body.right, Rect::from_min_max(pos2(1130.0, 44.0), pos2(1430.0, 890.0)));
    }
}
