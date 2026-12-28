//! A dock changes the visible tools, never the page, tab groups or subscription.
use super::*;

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
    prefer_inspector: bool,
    pub requested_tree: Option<String>,
    pub suspended_tray: Option<usize>,
}

pub(super) const RAIL: f32 = 36.;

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
                Files if !self.files.contains_key(&self.scope()) => None,
                Files | Changes => Some(Inspector::Chat),
                Tasks => Some(Inspector::Logs),
                _ => None,
            })
    }

    pub(super) fn left_visible(&self, width: f32) -> bool {
        self.maximized == Some(0)
            || (self.maximized.is_none()
                && !self.hide_left
                && (width >= 1020.
                    || (self.docks.opened_left
                        && width >= 840.
                        && !(self.docks.prefer_inspector
                            && !self.hide_right
                            && self.inspector().is_some()))))
    }

    pub(super) fn right_visible(&self, width: f32) -> bool {
        self.inspector().is_some()
            && (self.maximized == Some(1)
                || (self.maximized.is_none()
                    && !self.hide_right
                    && !self.tabs.multiple()
                    && width >= 840.
                    && (width >= 1020. || !self.left_visible(width))))
    }

    pub(super) fn reveal_chat(&mut self) {
        self.hide_right = false;
        self.docks.right = None;
        self.docks.prefer_inspector = false;
        self.maximized = None;
    }

    pub(super) fn inspect(&mut self, tool: Inspector, width: f32) {
        let active = self.right_visible(width) && self.inspector() == Some(tool);
        self.maximized = None;
        self.hide_right = active;
        self.docks.right = Some(tool);
        self.docks.prefer_inspector = !active;
        if !active && (width < 840. || self.tabs.multiple()) {
            self.maximized = Some(1);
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
        v.maximized = (!active && width < 840.).then_some(0);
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
        let rail = || {
            column()
                .w(px(RAIL))
                .flex_shrink_0()
                .bg(rgb(p.panel))
                .border_color(rgb(p.line))
                .items_center()
                .py_1()
                .gap_1()
        };
        let mut left = rail().border_r_1();
        for (tool, icon, id, label) in [
            (Explorer::Files, UiIcon::Folder, "v-nav-Files", "vibe.files"),
            (
                Explorer::Projects,
                UiIcon::Projects,
                "v-nav-List",
                "vibe.projects",
            ),
            (
                Explorer::Changes,
                UiIcon::Changes,
                "v-nav-Changes",
                "vibe.diff",
            ),
        ] {
            left = left.child(
                self.vicon(id, icon, t(label), cx, move |s, _, cx| {
                    s.explore(tool, width, cx)
                })
                .when(v.left_visible(width) && v.explorer() == tool, |d| {
                    d.bg(rgb(p.selection))
                }),
            );
        }
        left = left
            .child(div().flex_1())
            .child(
                self.vicon(
                    "v-nav-Home",
                    UiIcon::Home,
                    t("vibe.home"),
                    cx,
                    |s, _, cx| {
                        if s.vibe.here.screen != Home {
                            s.navigate(Home, cx)
                        } else {
                            s.vibe.maximized = None;
                        }
                    },
                )
                .when(v.here.screen == Home, |d| d.bg(rgb(p.selection))),
            )
            .child(self.vicon(
                "v-nav-Projects",
                UiIcon::Plus,
                t("vibe.manage_projects"),
                cx,
                |s, _, _| s.vibe.open_setup(Projects),
            ));
        let mut right = rail().border_l_1();
        for (tool, id, icon, label) in [
            (Inspector::Chat, "v-nav-Chat", UiIcon::Response, "vibe.chat"),
            (Inspector::Tasks, "v-nav-Tasks", UiIcon::Tasks, "vibe.tasks"),
            (Inspector::Usage, "v-nav-Usage", UiIcon::Usage, "vibe.usage"),
        ] {
            let page = match tool {
                Inspector::Tasks => Some(Tasks),
                Inspector::Usage => None,
                _ => Some(Chat),
            };
            right = right.child(
                self.vicon(id, icon, t(label), cx, move |s, _, cx| {
                    let page = page.unwrap_or(s.vibe.here.screen);
                    if tool == Inspector::Usage && s.vibe.here.screen == Home {
                        // Home lists the usage of every connected host itself.
                        s.vibe.maximized = None;
                        s.vibe.navigation.reset_scroll("v-summary");
                    } else if s.vibe.here.screen == Home || s.vibe.here.project.is_empty() {
                        s.navigate(page, cx);
                    } else if tool != Inspector::Usage && s.vibe.here.screen == page {
                        s.vibe.maximized = None;
                        s.vibe.hide_right = true;
                    } else {
                        s.vibe.inspect(tool, width);
                    }
                })
                .when(v.right_visible(width) && v.inspector() == Some(tool), |d| {
                    d.bg(rgb(p.selection))
                }),
            );
        }
        right = right.child(div().flex_1()).child(self.vicon(
            "v-nav-Settings",
            UiIcon::Sliders,
            t("vibe.setup"),
            cx,
            |s, _, _| s.vibe.open_setup(Settings),
        ));
        (left, right)
    }
}
