//! A narrow scrollbar that stays visible beside a scrolled area. GPUI draws none itself.
use crate::{Desktop, workspace::Axis, workspace_ui::scroll_thumb};
use gpui::{prelude::*, *};

pub(crate) const SCROLLBAR_WIDTH: f32 = 6.;

/// A thumb held by the pointer.
pub(crate) struct ScrollDrag {
    handle: ScrollHandle,
    axis: Axis,
    /// Where the pointer holds the thumb, from the thumb's start.
    grab: f32,
}

struct Track {
    start: f32,
    viewport: f32,
    max: f32,
    offset: f32,
}
impl Track {
    fn new(handle: &ScrollHandle, axis: Axis) -> Self {
        let (bounds, max, offset) = (handle.bounds(), handle.max_offset(), handle.offset());
        let (start, viewport, max, offset) = match axis {
            Axis::Horizontal => (bounds.left(), bounds.size.width, max.width, offset.x),
            Axis::Vertical => (bounds.top(), bounds.size.height, max.height, offset.y),
        };
        Self {
            start: start.into(),
            viewport: viewport.into(),
            max: max.into(),
            offset: offset.into(),
        }
    }
    fn thumb(&self) -> Option<(f32, f32)> {
        scroll_thumb(self.viewport, self.max, self.offset)
    }
}

fn along(position: Point<Pixels>, axis: Axis) -> f32 {
    match axis {
        Axis::Horizontal => position.x.into(),
        Axis::Vertical => position.y.into(),
    }
}

impl ScrollDrag {
    /// Holds the thumb where it was pressed; a press beside it brings its middle there.
    fn press(handle: ScrollHandle, axis: Axis, position: Point<Pixels>) -> Option<Self> {
        let track = Track::new(&handle, axis);
        let (thumb, length) = track.thumb()?;
        let inside = along(position, axis) - track.start - thumb;
        let drag = Self {
            handle,
            axis,
            grab: if (0. ..=length).contains(&inside) {
                inside
            } else {
                length / 2.
            },
        };
        drag.move_to(position);
        Some(drag)
    }
    pub fn move_to(&self, position: Point<Pixels>) {
        let track = Track::new(&self.handle, self.axis);
        let Some((_, length)) = track.thumb() else {
            return;
        };
        let room = track.viewport - length;
        if room <= 0. {
            return;
        }
        let thumb = along(position, self.axis) - track.start - self.grab;
        let moved = px(-(thumb / room).clamp(0., 1.) * track.max);
        let mut offset = self.handle.offset();
        match self.axis {
            Axis::Horizontal => offset.x = moved,
            Axis::Vertical => offset.y = moved,
        }
        self.handle.set_offset(offset);
    }
}

impl Desktop {
    /// The track always shows; the thumb shows while the content overflows. Place it
    /// along the scrolled element so that both have the same length.
    pub(crate) fn scrollbar(
        &self,
        selector: String,
        handle: &ScrollHandle,
        axis: Axis,
        cx: &mut Context<Self>,
    ) -> Div {
        let thumb_color = rgb(self.palette.control_border);
        let (press, paint) = (handle.clone(), handle.clone());
        div()
            .debug_selector(move || selector.clone())
            .flex_none()
            .map(|d| match axis {
                Axis::Horizontal => d.w_full().h(px(SCROLLBAR_WIDTH)),
                Axis::Vertical => d.h_full().w(px(SCROLLBAR_WIDTH)),
            })
            .bg(rgb(self.palette.line))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    s.pointer.scroll_drag = ScrollDrag::press(press.clone(), axis, e.position);
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        // Read at paint time so the thumb matches this frame's layout.
                        let Some((start, length)) = Track::new(&paint, axis).thumb() else {
                            return;
                        };
                        let thumb = match axis {
                            Axis::Horizontal => Bounds::new(
                                point(bounds.left() + px(start), bounds.top()),
                                size(px(length), bounds.size.height),
                            ),
                            Axis::Vertical => Bounds::new(
                                point(bounds.left(), bounds.top() + px(start)),
                                size(bounds.size.width, px(length)),
                            ),
                        };
                        window.paint_quad(
                            fill(thumb, thumb_color).corner_radii(px(SCROLLBAR_WIDTH / 2.)),
                        );
                    },
                )
                .size_full(),
            )
    }
}
