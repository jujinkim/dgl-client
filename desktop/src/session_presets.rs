use super::*;
use dgl_core::connection::{Completion, State};

#[derive(Clone)]
pub(super) struct Editor {
    pub host: String,
    pub original: Option<String>,
    pub name: Entity<TextInput>,
    pub directory: Entity<TextInput>,
    pub settings: bool,
    pub error: Option<String>,
    lookup: Option<(u64, u64, u64)>,
}

/// A click may start a connection. Submit once it can list sessions, in the same generation.
pub(super) struct Pending {
    pub generation: u64,
    pub request: Option<u64>,
    pub name: String,
    directory: String,
}
impl Pending {
    pub fn submit_if_ready(
        &mut self,
        connection: &Connection,
        state: &State,
    ) -> dgl_core::Result<()> {
        // Trust approval explicitly replaces the connection before the waiting click is submitted.
        if self.request.is_none() && state.phase == Phase::TrustRequired {
            return Ok(());
        }
        if state.generation.connection != self.generation {
            return Err(dgl_core::Error::StaleGeneration);
        }
        if self.request.is_none() && !state.checking {
            if state.browses_sessions() {
                self.request = Some(connection.action(Action::OpenPreset {
                    name: self.name.clone(),
                    directory: self.directory.clone(),
                    generation: self.generation,
                })?);
            } else if !session_tabs::PendingTarget::waits_for(&state.phase)
                && state.phase != Phase::Reconnecting
            {
                return Err(dgl_core::Error::NotReady);
            }
        }
        Ok(())
    }
    pub fn error(&self, error: dgl_core::Error) -> String {
        let detail = if self.directory.is_empty() {
            error.to_string()
        } else {
            format!("{} · {error}", self.directory)
        };
        tr!("presets.open_failed", self.name, detail)
    }
}

pub(super) fn directory_result(
    dialog: &mut Option<Dialog>,
    state: &State,
    result: &Completion,
    cx: &mut Context<Desktop>,
) -> bool {
    let Some(Dialog::Preset(editor)) = dialog else {
        return false;
    };
    if editor.lookup != Some((state.handle, state.generation.connection, result.request_id)) {
        return false;
    }
    editor.lookup = None;
    if let Some(path) = &result.value
        && editor.directory.read(cx).content.is_empty()
    {
        editor
            .directory
            .update(cx, |input, cx| input.set_content(path, cx));
    }
    true
}

impl Desktop {
    fn preset_exists(&self, host: &str, name: &str) -> bool {
        self.local
            .session_presets
            .get(host)
            .is_some_and(|m| m.contains_key(name))
    }
    pub(super) fn edit_preset(
        &mut self,
        host: &str,
        original: Option<String>,
        name: &str,
        lookup: Option<(u64, u64, u64)>,
        settings: bool,
        cx: &mut Context<Self>,
    ) {
        let path = self
            .local
            .session_presets
            .get(host)
            .and_then(|m| original.as_ref().and_then(|n| m.get(n)))
            .map(String::as_str)
            .unwrap_or("");
        self.dialog = Some(Dialog::Preset(Editor {
            host: host.into(),
            original,
            settings,
            lookup,
            error: None,
            name: cx.new(|cx| TextInput::selected(name, "common.name", cx)),
            directory: cx.new(|cx| TextInput::new(path, "presets.folder_hint", false, cx)),
        }));
    }
    pub(super) fn save_preset(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Preset(edit)) = self.dialog.clone() else {
            return;
        };
        let name = edit.name.read(cx).content.to_string();
        let directory = edit.directory.read(cx).content.to_string();
        let error = if dgl_core::command::validate_preset(&name, &directory).is_err() {
            Some(t("presets.invalid"))
        } else if edit.original.as_ref() != Some(&name) && self.preset_exists(&edit.host, &name) {
            Some(t("presets.duplicate"))
        } else {
            None
        };
        if let Some(error) = error {
            if let Some(Dialog::Preset(e)) = &mut self.dialog {
                e.error = Some(error.into());
            }
            return;
        }
        let previous = self.local.session_presets.get(&edit.host).cloned();
        let entries = self
            .local
            .session_presets
            .entry(edit.host.clone())
            .or_default();
        if let Some(old) = &edit.original {
            entries.remove(old);
        }
        entries.insert(name, directory);
        if self.save() {
            self.dismiss_dialog(cx);
        } else {
            self.local.session_presets.remove(&edit.host);
            if let Some(previous) = previous {
                self.local.session_presets.insert(edit.host, previous);
            }
        }
    }
    pub(super) fn remove_preset(&mut self, host: &str, name: &str) {
        let Some(entries) = self.local.session_presets.get_mut(host) else {
            return;
        };
        let Some(previous) = entries.remove(name) else {
            return;
        };
        if entries.is_empty() {
            self.local.session_presets.remove(host);
        }
        if !self.save() {
            self.local
                .session_presets
                .entry(host.into())
                .or_default()
                .insert(name.into(), previous);
        }
    }
    pub(super) fn preset_opening(&self, host: &HostProfile, name: &str) -> bool {
        self.tabs.iter().any(|tab| {
            tab.preset.as_ref().is_some_and(|p| p.name == name)
                && session_tabs::same_host(&tab.host, host)
        })
    }
    pub(super) fn open_preset(&mut self, host: &HostProfile, name: &str, cx: &mut Context<Self>) {
        // The listing may have moved to another tab since the first click.
        if self.preset_opening(host, name) {
            return;
        }
        let Some(directory) = self
            .local
            .session_presets
            .get(&host.id)
            .and_then(|m| m.get(name))
            .cloned()
        else {
            return;
        };
        let selected = self.workspace.selected();
        let existing = self
            .tabs
            .iter()
            .filter(|t| session_tabs::same_host(&t.host, host))
            .filter(|t| {
                let state = t.connection.state();
                state.browses_sessions()
                    || session_tabs::PendingTarget::waits_for(&state.phase)
                    || state.phase == Phase::Reconnecting
            })
            .max_by_key(|t| {
                (
                    t.connection.state().browses_sessions(),
                    selected == Some(t.id),
                )
            })
            .map(|t| t.id);
        let Some(id) = existing.or_else(|| self.start_tab(host_tree::probe_host(host), cx)) else {
            return;
        };
        let index = self.tabs.iter().position(|t| t.id == id).unwrap();
        if !self.tabs[index].connection.state().browses_sessions() {
            self.activate_tab(id);
        }
        let tab = &mut self.tabs[index];
        let state = tab.connection.state();
        let mut pending = Pending {
            generation: state.generation.connection,
            request: None,
            name: name.into(),
            directory,
        };
        match pending.submit_if_ready(&tab.connection, &state) {
            Ok(()) => tab.preset = Some(pending),
            Err(error) => self.snackbar.show_snackbar(pending.error(error)),
        }
        crate::cadence::wake();
    }
    pub(super) fn preset_progress(&self, id: &str) -> Div {
        let selector = format!("{id}-connecting");
        div()
            .debug_selector(move || selector)
            .flex_shrink_0()
            .whitespace_nowrap()
            .rounded_sm()
            .px_1()
            .text_size(px(12.))
            .line_height(px(17.))
            .font_weight(FontWeight::MEDIUM)
            .bg(rgb(self.palette.selection))
            .text_color(rgb(self.palette.fg))
            .child(t("presets.connecting"))
    }
    pub(super) fn preset_star(&self, id: String) -> Div {
        div()
            .debug_selector(move || id)
            .flex()
            .flex_shrink_0()
            .child(
                UiIcon::Star
                    .render(self.palette.muted)
                    .size(px(14.))
                    .opacity(0.8),
            )
    }
    pub(super) fn preset_row(
        &self,
        host: &HostProfile,
        name: String,
        cx: &mut Context<Self>,
    ) -> Div {
        let host = host.clone();
        let id = format!("preset-row-{}-{name}", host.id);
        let menu = format!("{id}-menu");
        let star_id = format!("{id}-preset-star");
        let opened = self.menu.as_ref() == Some(&menu);
        let progress = self
            .preset_opening(&host, &name)
            .then(|| self.preset_progress(&id));
        let click = name.clone();
        let target = host.clone();
        let remove = name.clone();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        self.button_base(id, cx, move |s, _, cx| {
                            s.open_preset(&target, &click, cx)
                        })
                        .flex_1()
                        .min_w_0()
                        .flex_shrink()
                        .flex()
                        .items_center()
                        .gap_1()
                        .native_tooltip(name.clone())
                        .text_color(rgb(self.palette.muted))
                        .child(self.preset_star(star_id))
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .children(progress),
                    )
                    .child(
                        self.button(menu.clone(), UiIcon::More, cx, move |s, _, _| {
                            s.toggle_menu(menu.clone())
                        })
                        .w(px(28.))
                        .px_0(),
                    ),
            )
            .when(opened, |d| {
                d.child(self.sidebar_menu_button(
                    format!("remove-preset-{}-{remove}", host.id),
                    t("presets.remove"),
                    cx,
                    move |s, _, _| {
                        s.menu = None;
                        s.remove_preset(&host.id, &remove);
                    },
                ))
            })
    }
    pub(super) fn preset_settings(&self, cx: &mut Context<Self>) -> Div {
        let hosts: Vec<_> = std::iter::once(self.local_host())
            .chain(self.local.hosts.iter().cloned())
            .collect();
        let selected = self
            .settings
            .preset_host
            .as_deref()
            .or_else(|| self.active_source().map(|(host, _)| host.id.as_str()));
        let host = hosts
            .iter()
            .find(|h| Some(h.id.as_str()) == selected)
            .unwrap_or(&hosts[0]);
        let choices = hosts
            .iter()
            .map(|h| {
                let id = h.id.clone();
                self.settings_choice(
                    format!("preset-host-{id}"),
                    h.alias.clone(),
                    h.id == host.id,
                    cx,
                    move |s, _, _| s.settings.preset_host = Some(id.clone()),
                )
                .into_any_element()
            })
            .collect();
        let mut rows = vec![
            self.settings_stack(Some(t("common.host").into()), None, choices)
                .into_any_element(),
        ];
        let id = host.id.clone();
        for (name, path) in self.local.session_presets.get(&id).into_iter().flatten() {
            let edit_host = id.clone();
            let edit_name = name.clone();
            let remove_host = id.clone();
            let remove_name = name.clone();
            let actions = div()
                .flex()
                .gap_2()
                .child(self.settings_action(
                    format!("edit-preset-{name}"),
                    t("common.edit"),
                    settings_ui::ActionKind::Normal,
                    cx,
                    move |s, _, cx| {
                        s.edit_preset(
                            &edit_host,
                            Some(edit_name.clone()),
                            &edit_name,
                            None,
                            true,
                            cx,
                        )
                    },
                ))
                .child(self.settings_action(
                    format!("remove-preset-{name}"),
                    t("presets.remove"),
                    settings_ui::ActionKind::Normal,
                    cx,
                    move |s, _, _| s.remove_preset(&remove_host, &remove_name),
                ));
            rows.push(
                self.settings_row(name.clone(), Some(path.clone().into()), actions)
                    .into_any_element(),
            );
        }
        rows.push(
            self.settings_action(
                "preset-add",
                t("presets.register"),
                settings_ui::ActionKind::Primary,
                cx,
                move |s, _, cx| s.edit_preset(&id, None, "", None, true, cx),
            )
            .into_any_element(),
        );
        div().child(self.settings_group_marked(
            "preset-group",
            Some(host.alias.clone().into()),
            None,
            rows,
            host.id != local_host::ID,
        ))
    }
}
