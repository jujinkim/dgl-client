//! A dock changes the visible tools, never the page, tab groups or subscription.
use super::*;
use crate::rail_order::{RailGroup, RailIcon};

/// Opening a side tool explicitly can reveal it even when the automatic layout
/// would hide it. Only the bottom tray can replace the workspace.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Raised {
    Left,
    Right,
    Tray,
}

pub(super) struct DockWidths {
    pub left: f32,
    pub right: f32,
    pub drawer: Option<Raised>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Explorer {
    Files,
    Projects,
    Changes,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Inspector {
    Chat,
    Tasks,
    Logs,
    Usage,
}

#[derive(Default)]
pub(super) struct Docks {
    pub left: Option<Explorer>,
    pub right: Option<Inspector>,
    pub opened_left: bool,
    // Between the two- and three-column breakpoints only one side fits.
    pub(super) prefer_inspector: bool,
    pub requested_tree: Option<String>,
    pub suspended_tray: Option<usize>,
}

impl Panel {
    pub(super) fn explorer(&self) -> Explorer {
        if self.here.screen == Home || self.switching_page() {
            return Explorer::Projects;
        }
        if self.tabs.multiple() && self.docks.left.is_none() {
            return Explorer::Projects;
        }
        self.docks.left.unwrap_or(match self.here.screen {
            Changes => Explorer::Changes,
            _ => Explorer::Files,
        })
    }

    pub(super) fn inspector(&self) -> Option<Inspector> {
        if self.switching_page() || self.here.screen == Home {
            return None;
        }
        self.docks
            .right
            .filter(|tool| {
                !matches!(
                    (tool, self.here.screen),
                    (Inspector::Chat, Chat) | (Inspector::Tasks, Tasks)
                )
            })
            .or(match self.here.screen {
                Files | Changes => Some(Inspector::Chat),
                Tasks => Some(Inspector::Logs),
                _ => None,
            })
    }

    fn explorer_width(&self, width: f32) -> f32 {
        self.sizes[0].min((width * 0.26).max(190.))
    }

    pub(super) fn left_visible(&self, width: f32) -> bool {
        self.raised == Some(Raised::Left)
            || (self.raised != Some(Raised::Tray)
                && !self.hide_left
                // Never let the automatic explorer turn a split into a single group.
                && (!self.tabs.multiple()
                    || width - RAIL * 2. - self.explorer_width(width) - 4.
                        >= self.tabs.workspace.layout.minimum().0)
                && (width >= 1020.
                    || (self.raised.is_none() && self.docks.opened_left
                        && width >= 840.
                        // Split tabs suppress automatic inspectors, whichever page has focus.
                        && !(self.docks.prefer_inspector
                            && !self.hide_right
                            && !self.tabs.multiple()
                            && self.inspector().is_some()))))
    }

    pub(super) fn right_visible(&self, width: f32) -> bool {
        self.inspector().is_some()
            && (self.raised == Some(Raised::Right)
                || (self.raised.is_none()
                    && !self.hide_right
                    && !self.tabs.multiple()
                    && width >= 840.
                    && (width >= 1020. || !self.left_visible(width))))
    }

    pub(super) fn dock_widths(&self, width: f32) -> DockWidths {
        let available = (width - RAIL * 2.).max(0.);
        let mut left = if self.left_visible(width) {
            self.explorer_width(width)
        } else {
            0.
        };
        let mut right = if self.right_visible(width) {
            self.sizes[1].min((width * 0.37).max(240.))
        } else {
            0.
        };
        // If the panel would squeeze out the editor or a split group, let it
        // float over only part of the workspace. Keep the layout underneath.
        let minimum = if self.tabs.multiple() {
            self.tabs.workspace.layout.minimum().0
        } else {
            crate::workspace::MIN_WIDTH
        };
        let mut drawer = None;
        let cap = (available - 48.).max(0.);
        if self.raised == Some(Raised::Left) && available - left - 4. < minimum {
            left = left.min(cap);
            drawer = Some(Raised::Left);
        } else if self.raised == Some(Raised::Right)
            && right > 0.
            && available - left - right - 8. < minimum
        {
            right = right.min(cap);
            drawer = Some(Raised::Right);
        }
        DockWidths {
            left,
            right,
            drawer,
        }
    }

    pub(super) fn reveal_chat(&mut self) {
        self.hide_right = false;
        self.docks.right = None;
        self.docks.prefer_inspector = false;
        self.raised = None;
    }

    pub(super) fn inspect(&mut self, tool: Inspector, width: f32) {
        let active = self.right_visible(width) && self.inspector() == Some(tool);
        self.raised = None;
        self.hide_right = active;
        self.docks.right = Some(tool);
        self.docks.prefer_inspector = !active;
        if !active && (width < 840. || self.tabs.multiple()) {
            self.raised = Some(Raised::Right);
        }
    }
}

impl Desktop {
    pub(super) fn explore(&mut self, tool: Explorer, width: f32, cx: &mut Context<Self>) {
        let active = self.vibe.explorer() == tool && self.vibe.left_visible(width);
        if tool != Explorer::Projects && self.vibe.here.screen == Home {
            if self.vibe.here.project.is_empty() {
                self.vibe.open_setup(Projects);
                return;
            }
            self.vibe.go(Chat);
        }
        let v = &mut self.vibe;
        v.docks.left = Some(tool);
        v.docks.prefer_inspector = false;
        v.hide_left = active;
        v.docks.opened_left = !active;
        v.raised = (!active && (width < 840. || v.tabs.multiple())).then_some(Raised::Left);
        if !active && tool == Explorer::Changes {
            self.load_changes(cx);
        }
    }

    pub(super) fn load_changes(&mut self, cx: &mut Context<Self>) {
        let state = self.vibe.state();
        self.dispatch(state.version,json!({"op":"git","workspace":state.workspaces.iter().find(|w|w.status=="review").map(|w|&w.id)}),cx);
    }

    pub(super) fn prepare_explorer(&mut self, width: f32, cx: &mut Context<Self>) {
        let v = &self.vibe;
        let key = v.scope();
        let state = v.state();
        if v.left_visible(width)
            && v.explorer() == Explorer::Files
            && v.setup.is_none()
            && !v.switching_page()
            && v.prompt.is_none()
            && state.connected
            && !state.busy
            && state.selected().is_some()
            && !v.trees.contains_key(&key)
            && v.docks.requested_tree.as_ref() != Some(&key)
        {
            let version = state.version;
            self.vibe.docks.requested_tree = Some(key);
            self.dispatch(version, json!({"op":"file", "name":"."}), cx);
        }
    }

    pub(super) fn rails(&self, width: f32, cx: &mut Context<Self>) -> (Div, Div) {
        let p = self.palette;
        let v = &self.vibe;
        let left = self
            .rail_group(RailGroup::VibeLeft, cx, |icon, glyph, cx| {
                let (tool, id, label) = match icon {
                    RailIcon::Files => (Explorer::Files, "v-nav-Files", "vibe.files"),
                    RailIcon::Projects => (Explorer::Projects, "v-nav-List", "vibe.projects"),
                    RailIcon::Changes => (Explorer::Changes, "v-nav-Changes", "vibe.diff"),
                    RailIcon::Home => {
                        return self
                            .vicon("v-nav-Home", glyph, t("vibe.home"), cx, |s, _, cx| {
                                if s.vibe.here.screen != Home {
                                    s.navigate(Home, cx)
                                } else {
                                    s.vibe.raised = None;
                                }
                            })
                            .when(v.here.screen == Home, |d| d.bg(rgb(p.selection)));
                    }
                    RailIcon::ManageProjects => {
                        return self.vicon(
                            "v-nav-Projects",
                            glyph,
                            t("vibe.manage_projects"),
                            cx,
                            |s, _, _| s.vibe.open_setup(Projects),
                        );
                    }
                    _ => unreachable!("not a left rail icon"),
                };
                self.vicon(id, glyph, t(label), cx, move |s, _, cx| {
                    s.explore(tool, width, cx)
                })
                .when(v.left_visible(width) && v.explorer() == tool, |d| {
                    d.bg(rgb(p.selection))
                })
            })
            .border_r_1();
        let right = self
            .rail_group(RailGroup::VibeRight, cx, |icon, glyph, cx| {
                let (tool, id, label, page) = match icon {
                    RailIcon::Chat => (Inspector::Chat, "v-nav-Chat", "vibe.chat", Some(Chat)),
                    RailIcon::Tasks => (Inspector::Tasks, "v-nav-Tasks", "vibe.tasks", Some(Tasks)),
                    RailIcon::Usage => (Inspector::Usage, "v-nav-Usage", "vibe.usage", None),
                    RailIcon::Settings => {
                        return self.vicon(
                            "v-nav-Settings",
                            glyph,
                            t("vibe.setup"),
                            cx,
                            |s, _, _| s.vibe.open_setup(Settings),
                        );
                    }
                    _ => unreachable!("not a right rail icon"),
                };
                self.vicon(id, glyph, t(label), cx, move |s, _, cx| {
                    let page = page.unwrap_or(s.vibe.here.screen);
                    if tool == Inspector::Usage && s.vibe.here.screen == Home {
                        // Home lists the usage of every connected host itself.
                        s.vibe.raised = None;
                        s.vibe.navigation.reset_scroll("v-summary");
                    } else if s.vibe.here.screen == Home || s.vibe.here.project.is_empty() {
                        s.navigate(page, cx);
                    } else if tool != Inspector::Usage && s.vibe.here.screen == page {
                        s.vibe.raised = None;
                        s.vibe.hide_right = true;
                    } else if tool != Inspector::Usage
                        && s.vibe.tabs.selected_elsewhere(&s.vibe.here, page)
                    {
                        // This chat already owns a visible list and editor. Focus its tab.
                        s.navigate(page, cx);
                    } else {
                        s.vibe.inspect(tool, width);
                    }
                })
                .when(v.right_visible(width) && v.inspector() == Some(tool), |d| {
                    d.bg(rgb(p.selection))
                })
            })
            .border_l_1();
        (left, right)
    }
}
