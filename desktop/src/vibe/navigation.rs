//! GPUI tabs can focus a control outside a clipped strip. Reveal it once on
//! keyboard traversal, without fighting wheel scrolling or live chat updates.
use super::*;
use std::cell::{Cell, RefCell};

#[derive(Default)]
pub(super) struct Navigation {
    buttons: RefCell<HashMap<SharedString, (FocusHandle, bool)>>,
    /// By page and list. Split groups can show the same kind of page side by side.
    scrolls: RefCell<HashMap<(String, &'static str), ScrollHandle>>,
    /// The page being drawn. Panels around the groups have none.
    pub(super) page: RefCell<String>,
    /// The tab being drawn without focus. Its controls only show their state.
    pub(super) still: Cell<Option<TabId>>,
    reveal: RefCell<Option<FocusHandle>>,
    anchors: std::rc::Rc<RefCell<HashMap<SharedString, Bounds<Pixels>>>>,
}

impl Navigation {
    pub(super) fn anchor(&self, id: &str) -> Option<Bounds<Pixels>> {
        self.anchors.borrow().get(id).copied()
    }
    pub(super) fn marker(&self, id: SharedString) -> impl IntoElement {
        let anchors = self.anchors.clone();
        canvas(
            move |bounds, _, _| {
                anchors.borrow_mut().insert(id, bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn reset_scroll(&self, id: &'static str) {
        self.scrolls.borrow_mut().retain(|(_, list), _| *list != id);
    }

    // Read-only comparisons have no controls to reveal between the first and last rows.
    pub(super) fn scroll_key(&self, id: &'static str, key: &str) -> bool {
        let scrolls = self.scrolls.borrow();
        let Some(scroll) = scrolls.get(&(self.page.borrow().clone(), id)) else {
            return false;
        };
        let mut offset = scroll.offset();
        let page = (scroll.bounds().size.height - px(24.)).max(px(1.));
        let end = -scroll.max_offset().height;
        offset.y = match key {
            "up" => offset.y + px(36.),
            "down" => offset.y - px(36.),
            "pageup" => offset.y + page,
            "pagedown" => offset.y - page,
            "home" => px(0.),
            "end" => end,
            _ => return false,
        }
        .clamp(end, px(0.));
        scroll.set_offset(offset);
        true
    }

    pub(super) fn reveal(&self, focus: Option<FocusHandle>) {
        *self.reveal.borrow_mut() = focus;
    }

    pub(super) fn take_reveal(&self, focus: &FocusHandle) -> bool {
        self.reveal
            .borrow_mut()
            .take_if(|target| target == focus)
            .is_some()
    }

    pub(super) fn begin_frame(&mut self) {
        // Drop handles for rows which have left the virtualized list.
        self.buttons
            .get_mut()
            .retain(|_, (_, used)| std::mem::take(used));
    }

    pub(super) fn button(&self, id: &SharedString, cx: &App) -> FocusHandle {
        let mut buttons = self.buttons.borrow_mut();
        let (focus, used) = buttons
            .entry(id.clone())
            .or_insert_with(|| (cx.focus_handle().tab_stop(true), false));
        *used = true;
        focus.clone()
    }

    pub(super) fn rendered_button(&self, id: &SharedString) -> Option<FocusHandle> {
        let buttons = self.buttons.borrow();
        let (focus, used) = buttons.get(id)?;
        used.then(|| focus.clone())
    }

    /// The position of this list on the page being drawn.
    pub(super) fn scroll(&self, id: &'static str) -> ScrollHandle {
        let list = (self.page.borrow().clone(), id);
        self.scrolls.borrow_mut().entry(list).or_default().clone()
    }

    fn viewport(&self, view: Div, id: &'static str, horizontal: bool) -> Stateful<Div> {
        let scroll = self.scroll(id);
        let handle = scroll.clone();
        view.on_children_prepainted(move |_, window, _| {
            let Some(item) = window.take_autoscroll() else {
                return;
            };
            let area = scroll.bounds();
            let mut offset = scroll.offset();
            let (pos, start, end, low, high) = if horizontal {
                (
                    &mut offset.x,
                    item.left(),
                    item.right(),
                    area.left(),
                    area.right(),
                )
            } else {
                (
                    &mut offset.y,
                    item.top(),
                    item.bottom(),
                    area.top(),
                    area.bottom(),
                )
            };
            if start < low || end - start > high - low {
                *pos += low - start;
            } else if end > high {
                *pos += high - end;
            } else {
                return;
            }
            scroll.set_offset(offset);
            window.refresh();
        })
        .id(id)
        .track_scroll(&handle)
        // A request from a sibling must never move this viewport.
        .child(
            canvas(
                |_, window, _| {
                    window.take_autoscroll();
                },
                |_, _, _, _| {},
            )
            .absolute(),
        )
    }
}

impl Desktop {
    pub(super) fn vstrip(&self, id: &'static str) -> Stateful<Div> {
        self.vibe
            .navigation
            .viewport(toolbar(self.palette), id, true)
            .overflow_x_scroll()
    }
}

impl Panel {
    pub(super) fn list(&self, id: &'static str) -> Stateful<Div> {
        self.navigation
            .viewport(column().flex_1(), id, false)
            .overflow_y_scroll()
    }
}
