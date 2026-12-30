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
        let about_project = matches!(panel, ProjectMenu | ArchivedChats | AutoArchive);
        let panel = if panel != Switcher && !about_project && self.state().selected().is_none() {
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
            self.model_query = None;
            self.model_agent.clear();
        }
        if panel == ImportSettings {
            self.navigation.reset_scroll("v-import-list");
        }
        if !about_project {
            self.menu = None;
        }
        self.import = None;
        self.restore_control = None;
        self.setup = Some(panel);
        self.draft_drag = None;
        self.expanded_draft = (panel == EditDraft).then(|| self.key());
        if panel != EditDraft {
            self.reference = None;
        }
        self.tick = 0;
    }

    pub(super) fn close_setup(&mut self) {
        self.setup = None;
        self.expanded_draft = None;
        self.category = None;
        self.restore_control = None;
        self.import = None;
        self.expanded_agent = None;
        self.menu = None;
        self.project_host = None;
        self.registration = None;
    }

    pub(super) fn back_setup(&mut self) {
        if self.interval_saving() {
            return;
        }
        if self.setup == Some(ImportSettings) {
            self.back_import();
        } else if self.setup == Some(Models)
            && self.picker != "chat"
            && !self.picker.starts_with("task:")
        {
            self.open_setup(Settings);
            let picker = if self.picker.starts_with("add:") {
                "add"
            } else {
                &self.picker
            };
            self.restore_control = Some(format!("v-picker-{picker}").into());
        } else if let Some(menu) = self.menu.take() {
            self.leave_project_menu(menu);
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
        self.reveal_chat();
        self.docks.left = None;
    }
}

impl Desktop {
    fn chat_menu(&self, cx: &mut Context<Self>) -> Div {
        let mut menu = column().flex_1().p_1();
        if let Some(chat) = self
            .vibe
            .state()
            .chat()
            .filter(|_| self.vibe.state().connected)
        {
            menu = menu
                .child(
                    self.ask(
                        "v-rename",
                        t("vibe.rename"),
                        t("vibe.name"),
                        json!({"op":"rename"}),
                        cx,
                    )
                    .w_full()
                    .px(px(GUTTER))
                    .justify_start(),
                )
                .child(
                    self.vbtn(
                        "v-archive",
                        t(if chat.archived > 0 {
                            "vibe.resume"
                        } else {
                            "vibe.archive"
                        }),
                        cx,
                        self.archive_action(chat),
                    )
                    .w_full()
                    .px(px(GUTTER))
                    .justify_start(),
                )
                .child(
                    self.ask(
                        "v-delete",
                        t("vibe.delete"),
                        "",
                        json!({"op":"delete","context":chat.name}),
                        cx,
                    )
                    .text_color(rgb(self.palette.danger))
                    .w_full()
                    .px(px(GUTTER))
                    .justify_start(),
                );
        }
        menu.child(
            self.vrow("v-chat-settings", t("vibe.setup"), cx, |s, _, _| {
                s.vibe.open_setup(Settings)
            })
            .w_full(),
        )
    }

    fn settings_categories(&self, narrow: bool, cx: &mut Context<Self>) -> Div {
        let current = self.vibe.category.or((!narrow).then_some(0));
        let mut body = div().flex().min_h_0().min_w_0().flex_1();
        if narrow && current.is_some() {
            return body.child(self.vibe_settings(cx));
        }
        let mut nav = self.vibe.list("v-categories").p_2().gap(px(2.));
        for (i, label) in [
            "vibe.agent_connections",
            "vibe.models_roles",
            "vibe.collaboration",
            "vibe.git_work",
        ]
        .into_iter()
        .enumerate()
        {
            nav = nav.child(
                self.vrow(format!("v-category-{i}"), t(label), cx, move |s, _, _| {
                    s.vibe.open_setup(Settings);
                    s.vibe.category = Some(i);
                    s.vibe.navigation.reset_scroll("v-settings");
                })
                .w_full()
                .h(px(36.))
                .when(current == Some(i), |d| {
                    d.bg(rgb(self.palette.selection))
                        .font_weight(FontWeight::SEMIBOLD)
                }),
            );
        }
        body = body.child(
            column()
                .bg(rgb(self.palette.panel))
                .when(narrow, |d| d.flex_1())
                .when(!narrow, |d| d.w(px(200.)).flex_shrink_0())
                .child(nav),
        );
        if current.is_some() {
            body = body.child(self.vibe_settings(cx));
        }
        body
    }

    pub(super) fn setup_panel(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let panel = self.vibe.setup?;
        let p = self.palette;
        if panel == Models && self.vibe.model_query.is_none() {
            self.vibe.model_query = Some(field("vibe.model_search", cx));
        }
        let size = w.viewport_size();
        let (vw, vh) = (f32::from(size.width), f32::from(size.height));
        let narrow = vw < 680.;
        let menu_button = self.vibe.menu.as_ref().map(|m| m.button.clone());
        let v = &self.vibe;
        // Keep the settings frame and category rail stationary on detail pages.
        let inside_settings = matches!(panel, Settings | ImportSettings)
            || (panel == Models && v.picker != "chat" && !v.picker.starts_with("task:"));
        let (name, width, height, anchor): (&str, f32, f32, Option<&str>) = match panel {
            EditDraft => ("vibe.expand_draft", 960., vh - 24., None),
            Projects => ("vibe.projects", 520., 480., None),
            Requests => ("vibe.approval", 560., 400., None),
            Switcher => ("vibe.projects", 340., 400., Some("v-switch")),
            ProjectMenu => (
                "vibe.project_actions",
                238.,
                CONTROL_HEIGHT * 2. + 10.,
                menu_button.as_ref().map(|b| b.as_ref()),
            ),
            ArchivedChats => ("vibe.archived_chats", 520., 480., None),
            AutoArchive => ("vibe.auto_archive", 420., 420., None),
            ChatMenu => (
                "vibe.chat_actions",
                238.,
                // One row for each action, the padding and the border.
                CONTROL_HEIGHT * if v.state().chat().is_some() { 4. } else { 1. } + 10.,
                Some("v-chat-menu"),
            ),
            Team => ("vibe.orchestrate", 460., 520., Some("v-orch")),
            Fast => (
                "vibe.fast_mode",
                380.,
                // The notes, the title and one row for each provider. The rest scrolls.
                190. + 66. * v.fast_agents().len() as f32,
                Some("v-fast"),
            ),
            Models if !inside_settings => (
                "vibe.choose",
                600.,
                560.,
                (v.picker == "chat").then_some("v-model"),
            ),
            Settings | Models | ImportSettings => (
                match panel {
                    Models => "vibe.choose",
                    ImportSettings => "vibe.import_project",
                    _ => "vibe.setup",
                },
                920.,
                680.,
                None,
            ),
        };
        let width = width.min(vw - 24.);
        let height = height.min(if inside_settings || panel == EditDraft {
            vh - 24.
        } else {
            vh * 0.8
        });
        let pos = anchor.and_then(|id| v.navigation.anchor(id)).map(|b| {
            let x = f32::from(b.left()).clamp(8., (vw - width - 8.).max(8.));
            let y = if matches!(panel, Models | Team | Fast) {
                f32::from(b.top()) - height - 4.
            } else {
                f32::from(b.bottom()) + 4.
            };
            (x, y.clamp(8., (vh - height - 8.).max(8.)))
        });
        let anchored = anchor.is_some();
        // A confirmation or the app's host editor owns focus while on top.
        let active = self.vibe.prompt.is_none() && self.dialog.is_none();
        if active {
            let input = (panel == EditDraft).then(|| self.composer(cx).focus_handle(cx));
            self.vibe
                .setup_modal
                .begin(name, input.iter().cloned().collect(), w, cx);
            if let Some(input) = input {
                self.vibe.setup_modal.restore_to(input);
            }
        }
        let state = self.vibe.target_state();
        let role = self
            .vibe
            .picker
            .strip_prefix("add:")
            .or_else(|| self.vibe.picker.strip_prefix("role:"));
        let heading = if let Some(role) = role.filter(|_| panel == Models) {
            format!("{}  ·  {role}", t(name))
        } else if self.vibe.menu.is_some() {
            self.project_heading(t(name))
        } else if let Some(project) = state.selected().filter(|_| panel != Projects) {
            format!(
                "{}  ·  {} / {}",
                t(name),
                self.host_label(self.vibe.target_host()),
                project.name
            )
        } else {
            t(name).to_owned()
        };
        let header = (!anchored).then(|| {
            toolbar(p)
                .when(
                    panel == Settings && narrow && self.vibe.category.is_some(),
                    |bar| {
                        bar.child(self.vicon(
                            "v-category-back",
                            UiIcon::ArrowLeft,
                            t("common.back"),
                            cx,
                            |s, _, _| s.vibe.category = None,
                        ))
                    },
                )
                .when(
                    matches!(panel, Models | ImportSettings) && !self.vibe.import_saving()
                        || self.vibe.menu.as_ref().is_some_and(|m| m.from.is_some())
                            && !self.vibe.interval_saving(),
                    |bar| {
                        bar.child(self.vicon(
                            "v-setup-back",
                            UiIcon::ArrowLeft,
                            t("common.back"),
                            cx,
                            |s, _, _| s.vibe.back_setup(),
                        ))
                    },
                )
                .child(title(heading))
                .when(state.busy, |bar| bar.child("…"))
                .when(!self.vibe.interval_saving(), |bar| {
                    bar.child(self.vicon(
                        "v-setup-close",
                        UiIcon::Close,
                        t("common.close"),
                        cx,
                        |s, _, _| s.vibe.close_setup(),
                    ))
                })
        });
        let content = match panel {
            EditDraft => self.draft_editor(cx),
            Projects => self.projects(cx),
            Models if !inside_settings => self.vibe_settings(cx),
            Team => column().flex_1().child(
                self.vibe
                    .list("v-team")
                    .p(px(GUTTER))
                    .gap_2()
                    .child(row().child(title(t("vibe.orchestrate"))))
                    .child(self.team_choices(false, cx)),
            ),
            Fast => column().flex_1().child(self.fast_choices(cx)),
            Settings | Models | ImportSettings => self.settings_categories(narrow, cx),
            Switcher => column()
                .flex_1()
                .child(
                    self.vibe
                        .list("v-switch-list")
                        .child(self.projects_list(true, cx)),
                )
                .child(
                    self.vrow("v-manage", t("vibe.manage_projects"), cx, |s, _, _| {
                        s.vibe.open_setup(Projects)
                    })
                    .w_full()
                    .h(px(36.)),
                ),
            ChatMenu => self.chat_menu(cx),
            ProjectMenu => self.project_menu(cx),
            ArchivedChats => self.archived_chats(cx),
            AutoArchive => self.auto_archive(cx),
            Requests => column().flex_1().child(
                self.vibe
                    .list("v-request-list")
                    .p(px(GUTTER))
                    .gap_3()
                    .children(
                        state
                            .approvals
                            .iter()
                            .map(|a| self.approval_row(a, true, cx)),
                    ),
            ),
        };
        let state = self.vibe.target_state();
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
            .when_some(pos, |d, (x, y)| d.absolute().left(px(x)).top(px(y)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(header)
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
            if let Some(id) = self.vibe.restore_control.take()
                && let Some(focus) = self.vibe.navigation.rendered_button(&id)
            {
                w.focus(&focus);
                self.vibe.navigation.reveal(Some(focus));
            }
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
                .when(!anchored, |d| d.bg(rgba(0x00000066)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, _, _, cx| {
                        if anchored {
                            s.vibe.back_setup();
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .child(popup),
        )
    }
}
