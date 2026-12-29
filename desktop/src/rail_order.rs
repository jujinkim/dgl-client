//! The user's order of the rail icons. Device-local like `host_order`: the file holds the
//! icons' stable IDs only, never positions, labels or commands.
use super::*;
use crate::shell::{CONTROL_HEIGHT, RAIL_GAP};
use std::{collections::BTreeMap, io::Read, path::Path};

pub(crate) const FILE: &str = "rail-order.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RailIcon {
    Explorer,
    Sftp,
    Files,
    Projects,
    Changes,
    Home,
    ManageProjects,
    Chat,
    Tasks,
    Usage,
    Settings,
}
use RailIcon::*;

/// Icons that sit together on a rail. An icon moves within its own group only: the
/// left and right rails open different docks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RailGroup {
    Manual,
    VibeLeft,
    VibeRight,
}

impl RailIcon {
    /// Saved on disk. Never rename or reuse one.
    fn id(self) -> &'static str {
        match self {
            Explorer => "explorer",
            Sftp => "sftp",
            Files => "files",
            Projects => "projects",
            Changes => "changes",
            Home => "home",
            ManageProjects => "manage-projects",
            Chat => "chat",
            Tasks => "tasks",
            Usage => "usage",
            Settings => "settings",
        }
    }

    fn glyph(self) -> UiIcon {
        match self {
            Explorer => UiIcon::Hosts,
            Sftp | Files => UiIcon::Folder,
            Projects => UiIcon::Projects,
            Changes => UiIcon::Changes,
            Home => UiIcon::Home,
            ManageProjects => UiIcon::Plus,
            Chat => UiIcon::Response,
            Tasks => UiIcon::Tasks,
            Usage => UiIcon::Usage,
            Settings => UiIcon::Sliders,
        }
    }
}

impl RailGroup {
    const ALL: [Self; 3] = [Self::Manual, Self::VibeLeft, Self::VibeRight];

    /// Stable JSON key for this rail.
    fn key(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::VibeLeft => "vibeLeft",
            Self::VibeRight => "vibeRight",
        }
    }

    fn default_icons(self) -> &'static [RailIcon] {
        match self {
            Self::Manual => &[Explorer, Sftp],
            Self::VibeLeft => &[Files, Projects, Changes, Home, ManageProjects],
            Self::VibeRight => &[Chat, Tasks, Usage, Settings],
        }
    }

    /// `saved` without unknown, foreign and repeated IDs. An icon the file does not know
    /// yet goes behind the one it follows by default.
    fn restore<'a>(self, saved: impl IntoIterator<Item = &'a str>) -> Vec<RailIcon> {
        let defaults = self.default_icons();
        let mut icons = Vec::with_capacity(defaults.len());
        for id in saved {
            if let Some(icon) = defaults.iter().find(|icon| icon.id() == id)
                && !icons.contains(icon)
            {
                icons.push(*icon);
            }
        }
        for (i, icon) in defaults.iter().enumerate() {
            if !icons.contains(icon) {
                let at = i
                    .checked_sub(1)
                    .and_then(|before| icons.iter().position(|icon| *icon == defaults[before]))
                    .map_or(0, |before| before + 1);
                icons.insert(at, *icon);
            }
        }
        icons
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RailOrder([Vec<RailIcon>; RailGroup::ALL.len()]);

impl Default for RailOrder {
    fn default() -> Self {
        Self(RailGroup::ALL.map(|group| group.default_icons().to_vec()))
    }
}

impl RailOrder {
    /// A missing or unreadable file, group or entry falls back to the default order.
    pub fn load(path: &Path) -> Self {
        let mut bytes = Vec::new();
        let saved = std::fs::File::open(path)
            .ok()
            .and_then(|f| f.take(65_537).read_to_end(&mut bytes).ok())
            .filter(|_| bytes.len() <= 65_536)
            .and_then(|_| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .unwrap_or_default();
        Self(RailGroup::ALL.map(|group| {
            let ids = saved.get(group.key()).and_then(|ids| ids.as_array());
            group.restore(ids.into_iter().flatten().filter_map(|id| id.as_str()))
        }))
    }

    fn save(&self, path: &Path) -> dgl_core::Result<()> {
        let groups: BTreeMap<_, Vec<_>> = RailGroup::ALL
            .iter()
            .map(|group| {
                let ids = self.icons(*group).iter().map(|icon| icon.id()).collect();
                (group.key(), ids)
            })
            .collect();
        let bytes = serde_json::to_vec_pretty(&groups).map_err(|_| dgl_core::Error::Storage)?;
        dgl_core::sync::save_private(path, &bytes)
    }

    fn icons(&self, group: RailGroup) -> &[RailIcon] {
        &self.0[group as usize]
    }

    /// Where `icon` would end up when dropped into the gap before the icon at `slot`
    /// (the count means the end). `None` when it is no icon of `group` or would not move.
    fn destination(&self, group: RailGroup, icon: RailIcon, slot: usize) -> Option<usize> {
        let icons = self.icons(group);
        let from = icons.iter().position(|i| *i == icon)?;
        let to = slot.min(icons.len());
        let to = to - usize::from(from < to);
        (to != from).then_some(to)
    }

    /// Returns whether the order changed.
    fn drop_at(&mut self, group: RailGroup, icon: RailIcon, slot: usize) -> bool {
        let Some(to) = self.destination(group, icon, slot) else {
            return false;
        };
        let icons = &mut self.0[group as usize];
        icons.retain(|i| *i != icon);
        icons.insert(to, icon);
        true
    }
}

/// An icon on its way to another place, and the gap it would drop into now.
#[derive(Clone, Copy)]
pub(crate) struct RailDrag {
    icon: RailIcon,
    slot: Option<usize>,
}

/// A see-through copy of the icon, which leaves the drop line below it visible.
struct Ghost {
    icon: UiIcon,
    palette: theme::Palette,
    offset: Point<Pixels>,
}
impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // GPUI measures the offset on the first motion, which may already be
        // several buttons away. Keep the copy centred on the pointer.
        let half = px(CONTROL_HEIGHT / 2.);
        div().child(
            div()
                .debug_selector(|| "rail-drag-preview".into())
                .relative()
                .left(self.offset.x - half)
                .top(self.offset.y - half)
                .size(px(CONTROL_HEIGHT))
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .bg(rgb(self.palette.selection))
                .opacity(0.7)
                .child(self.icon.render(self.palette.fg)),
        )
    }
}

/// Use the actual button centres, including the space between Vibe's top and bottom tools.
/// A drop exactly on another centre takes that button's place in either direction.
fn slot_at(bounds: &[Bounds<Pixels>], position: Point<Pixels>, from: usize) -> Option<usize> {
    let (rail, buttons) = bounds.split_last()?;
    if !rail.contains(&position) {
        return None;
    }
    let y = position.y;
    let slot = buttons
        .iter()
        .enumerate()
        .take_while(|(i, b)| y > b.center().y || (y == b.center().y && *i > from))
        .count();
    Some(slot)
}

impl Desktop {
    pub(crate) fn rail_group(
        &self,
        group: RailGroup,
        cx: &mut Context<Self>,
        button: impl Fn(RailIcon, UiIcon, &mut Context<Self>) -> Stateful<Div>,
    ) -> Div {
        let p = self.palette;
        let icons = self.rail_order.icons(group);
        let drag = self.pointer.rail_drag;
        let line = drag.and_then(|drag| {
            let slot = drag.slot?;
            let to = self.rail_order.destination(group, drag.icon, slot)?;
            Some((to, to < slot))
        });
        // Keep the original layout, with three top positions on each Vibe rail.
        let spacer = (group != RailGroup::Manual && icons.len() > 3).then_some(3);
        let bounds = Rc::new(RefCell::new(Vec::new()));
        let layout = bounds.clone();
        let preview = bounds.clone();
        let drop_bounds = bounds.clone();
        let mut column = shell::rail(p)
            .relative()
            .on_children_prepainted(move |mut children, _, _| {
                if let Some(i) = spacer {
                    children.remove(i);
                }
                *layout.borrow_mut() = children;
            })
            .on_drag_move::<RailIcon>(cx.listener(move |s, e: &DragMoveEvent<RailIcon>, _, cx| {
                let icon = *e.drag(cx);
                let Some(from) = s.rail_order.icons(group).iter().position(|i| *i == icon) else {
                    return;
                };
                let slot = slot_at(&preview.borrow(), e.event.position, from);
                if let Some(drag) = &mut s.pointer.rail_drag
                    && drag.slot != slot
                {
                    drag.slot = slot;
                    cx.notify();
                }
            }))
            // GPUI's on_drop also fires when a secondary button is released.
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseUpEvent, w, cx| {
                    let Some(drag) = s.pointer.rail_drag.take() else {
                        return;
                    };
                    if !cx.stop_active_drag(w) {
                        return;
                    }
                    if let Some(from) = s
                        .rail_order
                        .icons(group)
                        .iter()
                        .position(|i| *i == drag.icon)
                        && let Some(slot) = slot_at(&drop_bounds.borrow(), e.position, from)
                        && s.rail_order.drop_at(group, drag.icon, slot)
                    {
                        s.save_rail_order();
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        for (index, &icon) in icons.iter().enumerate() {
            if spacer == Some(index) {
                column = column.child(div().flex_1());
            }
            let view = cx.entity();
            let start = bounds.clone();
            let button = button(icon, icon.glyph(), cx)
                .when(drag.is_some_and(|drag| drag.icon == icon), |d| {
                    d.opacity(0.5)
                })
                .on_drag(icon, move |&icon, offset, w, cx| {
                    // The first motion starts the drag before any on_drag_move event.
                    let slot = slot_at(&start.borrow(), w.mouse_position(), index);
                    view.update(cx, |s, cx| {
                        s.pointer.rail_drag = Some(RailDrag { icon, slot });
                        cx.notify();
                    });
                    cx.new(|_| Ghost {
                        icon: icon.glyph(),
                        palette: p,
                        offset,
                    })
                });
            column = column.child(button.relative().when_some(
                line.filter(|(to, _)| *to == index),
                |button, (_, after)| {
                    let offset = px(-RAIL_GAP / 2. - 2.);
                    button.child(
                        div()
                            .debug_selector(|| "rail-drop-indicator".into())
                            .absolute()
                            .left_0()
                            .right_0()
                            .when(after, |d| d.bottom(offset))
                            .when(!after, |d| d.top(offset))
                            .h(px(2.))
                            .bg(rgb(p.accent)),
                    )
                },
            ));
        }
        // Measure the whole drop area alongside the icons, including the empty
        // space below the manual tools. Absolute positioning keeps the gaps intact.
        column.child(div().absolute().inset_0())
    }

    fn save_rail_order(&mut self) {
        if let Err(e) = self.rail_order.save(&self.path.with_file_name(FILE)) {
            self.snackbar.show_snackbar_with_duration(
                tr!("app.settings_save_failed", e),
                SnackbarDuration::Long,
            );
        }
    }

    /// Escape puts a dragged rail icon back. Returns whether there was one.
    pub(crate) fn cancel_rail_drag(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.pointer.rail_drag.take().is_none() || !cx.has_active_drag() {
            return false;
        }
        cx.stop_active_drag(w);
        cx.stop_propagation();
        w.prevent_default();
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests;
