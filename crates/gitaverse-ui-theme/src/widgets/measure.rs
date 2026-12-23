//! The width a view was drawn at (Rust addition). The panels around the graph can have any
//! width, so a row that hides its words when it gets narrow looks at its own width and not at
//! the window's.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Context, IntoElement, Pixels, Styled as _, canvas};

/// The width of a view in the last frame. The view holds one, puts [`probe`](Self::probe) into
/// the row it measures and reads [`get`](Self::get) while it renders.
#[derive(Debug, Clone, Default)]
pub struct MeasuredWidth(Rc<Cell<Option<Pixels>>>);

impl MeasuredWidth {
    /// The width, wide until the first frame was drawn.
    pub fn get(&self) -> Pixels {
        self.0.get().unwrap_or(Pixels::MAX)
    }

    /// An invisible element over its parent, which has to be `relative`. A new width reaches
    /// the view after this frame, which then asks for the next.
    pub fn probe<V: 'static>(&self, cx: &Context<'_, V>) -> impl IntoElement + use<V> {
        let width = Rc::clone(&self.0);
        let view = cx.entity().downgrade();
        canvas(
            move |bounds, _, cx| {
                if width.replace(Some(bounds.size.width)) != Some(bounds.size.width) {
                    cx.defer(move |cx| {
                        // A view that is gone needs no frame.
                        let _ = view.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}
