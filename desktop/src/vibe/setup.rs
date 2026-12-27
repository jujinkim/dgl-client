//! Temporary project and agent panels leave the workspace and its history in place.
use super::*;

impl Panel {
    // Browsing another host must not switch the editor, draft or terminal underneath.
    pub(super) fn target_host(&self) -> &str {
        self.project_host.as_deref().unwrap_or(&self.here.host)
    }

    pub(super) fn target_state(&self) -> &VibeHostOverview {
        self.host_state(self.target_host())
    }

    pub(super) fn open_setup(&mut self, panel: Setup) {
        let panel = if self.state().selected().is_none() {
            Projects
        } else {
            panel
        };
        if self.setup.is_none() {
            self.navigation.reset_scroll("v-hosts");
            self.navigation.reset_scroll("v-settings");
        }
        if panel == Models {
            self.navigation.reset_scroll("v-models");
        }
        self.setup = Some(panel);
        self.reference = None;
        self.tick = 0;
    }

    pub(super) fn close_setup(&mut self) {
        self.setup = None;
        self.expanded_agent = None;
        self.project_host = None;
        self.registration = None;
    }

    pub(super) fn back_setup(&mut self) {
        if self.setup == Some(Models) && self.picker != "chat" && !self.picker.starts_with("task:")
        {
            self.open_setup(Settings);
        } else {
            self.close_setup();
        }
    }

    pub(super) fn enter_project(&mut self, host: &str, project: String, conversation: String) {
        self.close_setup();
        self.requested = None;
        self.selecting = None;
        self.back.push(self.here.clone());
        self.forward.clear();
        self.here = Place {
            host: host.into(),
            project,
            conversation,
            screen: Chat,
        };
        self.tabs.open(&self.here, false);
        self.maximized = None;
        self.terminal = self
            .terminals
            .get(&self.scope())
            .and_then(|tabs| tabs.last().copied());
        self.task_scroll = ScrollHandle::new();
    }
}

impl Desktop {
    pub(super) fn setup_panel(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let panel = self.vibe.setup?;
        let p = self.palette;
        let (name, width, height) = match panel {
            Projects => ("vibe.projects", 500., 480.),
            Settings => ("vibe.setup", 584., 640.),
            Models => ("vibe.choose", 500., 480.),
        };
        // A confirmation or the app's host editor owns focus while on top.
        let active = self.vibe.prompt.is_none() && self.dialog.is_none();
        if active {
            self.vibe.setup_modal.begin(name, vec![], w, cx);
        }
        let state = self.vibe.target_state();
        let heading = match state.selected().filter(|_| panel != Projects) {
            Some(project) => format!(
                "{}  ·  {} / {}",
                t(name),
                self.host_label(self.vibe.target_host()),
                project.name
            ),
            None => t(name).to_owned(),
        };
        let header = toolbar(p)
            .when(panel == Models, |bar| {
                bar.child(self.vicon(
                    "v-setup-back",
                    UiIcon::ArrowLeft,
                    t("common.back"),
                    cx,
                    |s, _, _| s.vibe.back_setup(),
                ))
            })
            .child(title(heading))
            .when(state.busy, |bar| bar.child("…"))
            .child(self.vicon(
                "v-setup-close",
                UiIcon::Close,
                t("common.close"),
                cx,
                |s, _, _| s.vibe.close_setup(),
            ));
        let content = match panel {
            Projects => self.projects(cx),
            Settings | Models => self.vibe_settings(cx),
        };
        let popup = column()
            .debug_selector(|| "v-setup-panel".into())
            .w(px(width))
            .max_w_full()
            .h(px(height))
            .max_h_full()
            .overflow_hidden()
            .bg(rgb(p.bg))
            .rounded_md()
            .border_1()
            .border_color(rgb(p.line))
            .shadow_lg()
            .child(header)
            .child(content)
            .when(!state.error.is_empty(), |d| {
                d.child(
                    div()
                        .id("v-setup-error")
                        .max_h(px(60.))
                        .overflow_y_scroll()
                        .text_color(rgb(p.danger))
                        .px_2()
                        .py_1()
                        .child(state.error.clone()),
                )
            });
        if active {
            self.vibe.setup_modal.finish(w);
        }
        Some(
            div()
                .id("v-setup-overlay")
                .occlude()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .px_4()
                .py_6()
                .bg(rgba(0x00000066))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .child(popup),
        )
    }
}
