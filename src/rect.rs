use core::num::NonZeroU32;

/// A rectangular region of the buffer coordinate space.
#[derive(Clone, Copy, Debug)]
pub struct Rect {
    /// x coordinate of top left corner
    pub x: u32,
    /// y coordinate of top left corner
    pub y: u32,
    /// width
    pub width: NonZeroU32,
    /// height
    pub height: NonZeroU32,
}

/// Clamp the damage rectangle to be within the given bounds.
pub(crate) fn clamp_rect(rect: Rect, width: NonZeroU32, height: NonZeroU32) -> Option<Rect> {
    // The positions of the edges of the rectangle.
    let left = rect.x.min(width.get());
    let top = rect.y.min(height.get());
    let right = rect.x.saturating_add(rect.width.get()).min(width.get());
    let bottom = rect.y.saturating_add(rect.height.get()).min(height.get());

    Some(Rect {
        x: left,
        y: top,
        width: NonZeroU32::new(right - left)?,
        height: NonZeroU32::new(bottom - top)?,
    })
}
