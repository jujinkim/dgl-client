use super::*;

pub(super) struct Editor {
    document: Document,
    input: Entity<TextInput>,
    query: Entity<TextInput>,
    replacement: Entity<TextInput>,
    searching: bool,
    pub(super) saving: bool,
    pub(super) error: Option<String>,
    _observer: Subscription,
}

/// The opened file as the server last held it.
#[derive(Clone)]
enum Document {
    Remote(sftp::TextDocument),
    /// Lets tests edit without a server.
    #[cfg(test)]
    Memory(String),
}

impl Document {
    fn text(&self) -> &str {
        match self {
            Self::Remote(document) => document.text(),
            #[cfg(test)]
            Self::Memory(text) => text,
        }
    }
    fn path(&self) -> &str {
        match self {
            Self::Remote(document) => document.path(),
            #[cfg(test)]
            Self::Memory(_) => "/work/note.txt",
        }
    }
    async fn save(&self, text: String) -> Result<Self, String> {
        match self {
            Self::Remote(document) => document
                .save(text)
                .await
                .map(Self::Remote)
                .map_err(|e| e.to_string()),
            #[cfg(test)]
            Self::Memory(_) => Ok(Self::Memory(text)),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum EditorClose {
    Document(FileId),
    Browser(TabId),
    Quit,
}

impl Editor {
    fn new(document: Document, cx: &mut Context<Desktop>) -> Self {
        let input = cx.new(|cx| TextInput::code(document.text(), cx));
        let observer = cx.observe(&input, |_, _, cx| cx.notify());
        Self {
            document,
            input,
            _observer: observer,
            query: cx.new(|cx| TextInput::new("", "editor.find", false, cx)),
            replacement: cx.new(|cx| TextInput::new("", "editor.replace", false, cx)),
            searching: false,
            saving: false,
            error: None,
        }
    }
    fn dirty(&self, cx: &App) -> bool {
        self.input.read(cx).content.as_ref() != self.document.text()
    }
}

impl FileBrowser {
    pub(crate) fn files_focus(&self, cx: &App) -> FocusHandle {
        self.editor
            .as_ref()
            .map(|editor| editor.input.focus_handle(cx))
            .unwrap_or_else(|| self.focus.clone())
    }

    /// Whether keys typed with `focus` go to this browser or a shown field of its editor.
    pub(crate) fn takes_keys(&self, focus: &FocusHandle, cx: &App) -> bool {
        self.focus == *focus
            || self.editor.as_ref().is_some_and(|editor| {
                let is = |input: &Entity<TextInput>| input.focus_handle(cx) == *focus;
                is(&editor.input)
                    || (editor.searching && (is(&editor.query) || is(&editor.replacement)))
            })
    }

    pub(crate) fn editing(&self) -> bool {
        self.editor.is_some()
    }
}

impl Desktop {
    pub(crate) fn accept_text_editor(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::OpenFile(request)) = self.dialog.clone() else {
            return;
        };
        self.dialog = None;
        if !self.still_current(&request) || !request.can_edit() {
            self.snackbar.show_snackbar(t("files.source_changed"));
            return;
        }
        let id = request.id;
        let tab = self.files.get_mut(&id).unwrap();
        if tab.editor.is_some() || tab.busy.is_some() {
            return;
        }
        tab.error = None;
        tab.busy = Some("files.loading");
        let browser = tab.browser.clone();
        let task = self
            .runtime
            .spawn(async move { browser.open_text(&request.source, request.size).await });
        cx.spawn(async move |view, cx| {
            let result = task
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = view.update(cx, |s, cx| {
                let Some(tab) = s.files.get_mut(&id) else {
                    return;
                };
                tab.busy = None;
                match result {
                    Ok(document) => {
                        tab.editor = Some(Editor::new(Document::Remote(document), cx));
                        if s.active_files() == Some(id) && s.dialog.is_none() {
                            s.focus_active_tab(cx);
                        }
                    }
                    Err(error) => tab.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save_editor(&mut self, id: FileId, cx: &mut Context<Self>) {
        let Some(editor) = self.files.get_mut(&id).and_then(|t| t.editor.as_mut()) else {
            return;
        };
        if editor.saving || !editor.dirty(cx) {
            return;
        }
        let text = editor.input.read(cx).content.to_string();
        let document = editor.document.clone();
        editor.input.update(cx, |input, cx| {
            input.end_composition(cx);
            input.read_only = true;
        });
        editor.saving = true;
        editor.error = None;
        let task = self.runtime.spawn(async move { document.save(text).await });
        cx.spawn(async move |view, cx| {
            let result = task
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = view.update(cx, |s, cx| {
                let Some(tab) = s.files.get_mut(&id) else {
                    return;
                };
                let Some(editor) = &mut tab.editor else {
                    return;
                };
                editor.saving = false;
                editor.input.update(cx, |input, _| input.read_only = false);
                match result {
                    Ok(saved) => {
                        editor.document = saved;
                        if let Some(folder) = columns::parent(editor.document.path()) {
                            if folder == tab.folders.listing.path {
                                let path = folder.to_owned();
                                s.browse_files(id, Some(path), cx);
                            } else {
                                tab.folders.parents.remove(folder);
                                s.load_parents(id, cx);
                            }
                        }
                        s.snackbar.show_snackbar(t("editor.saved"));
                    }
                    Err(error) => editor.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// A save has a single owner until the server acknowledges it. Modal
    /// confirmation is only needed for drafts that would actually be lost.
    pub(crate) fn allow_editor_close(
        &mut self,
        target: EditorClose,
        cx: &mut Context<Self>,
    ) -> bool {
        if matches!(target, EditorClose::Quit) && self.vibe.saving() {
            self.snackbar.show_snackbar(t("editor.saving"));
            cx.notify();
            return false;
        }
        let mut dirty = matches!(target, EditorClose::Quit) && self.vibe.dirty(cx);
        for (&id, tab) in &self.files {
            let Some(editor) = &tab.editor else { continue };
            match target {
                EditorClose::Document(file) if file != id => continue,
                EditorClose::Browser(owner) if owner != tab.tab => continue,
                _ => {}
            }
            if editor.saving {
                self.snackbar.show_snackbar(t("editor.saving"));
                cx.notify();
                return false;
            }
            dirty |= editor.dirty(cx);
        }
        if dirty {
            self.dialog = Some(Dialog::Delete {
                title: t("editor.unsaved").into(),
                operation: DeleteOp::DiscardEditor(target),
            });
            cx.notify();
        }
        !dirty
    }

    pub(crate) fn discard_editor(&mut self, target: EditorClose, cx: &mut Context<Self>) {
        self.dialog = None;
        match target {
            EditorClose::Quit => cx.quit(),
            EditorClose::Document(id) => {
                if let Some(tab) = self.files.get_mut(&id) {
                    tab.editor = None;
                    self.modal.restore_to(tab.focus.clone());
                }
                self.focus_active_tab(cx);
            }
            EditorClose::Browser(tab) => {
                if let Some(id) = self.tab_files(tab) {
                    self.files.get_mut(&id).unwrap().editor = None;
                }
                self.request_close(tab, cx);
            }
        }
        cx.notify();
    }

    fn close_editor(&mut self, id: FileId, cx: &mut Context<Self>) {
        let target = EditorClose::Document(id);
        if self.allow_editor_close(target, cx) {
            self.discard_editor(target, cx);
        }
    }

    fn editor_command(
        &mut self,
        id: FileId,
        command: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.files.get_mut(&id).and_then(|tab| tab.editor.as_mut()) else {
            return;
        };
        match command {
            "save" => self.save_editor(id, cx),
            "close" => {
                self.close_editor(id, cx);
                if !self.files[&id].editing() {
                    w.focus(&self.files[&id].focus);
                }
            }
            "find" => {
                editor.searching = !editor.searching;
                let input = if editor.searching {
                    &editor.query
                } else {
                    &editor.input
                };
                w.focus(&input.focus_handle(cx));
            }
            "wrap" => editor.input.update(cx, |i, cx| i.toggle_wrap(cx)),
            "undo" | "redo" => editor
                .input
                .update(cx, |i, cx| i.history(command == "redo", cx)),
            "next" | "replace" | "all" => {
                let query = editor.query.read(cx).content.clone();
                let replacement = editor.replacement.read(cx).content.clone();
                let result = editor.input.update(cx, |i, cx| {
                    i.find_replace(
                        &query,
                        (command != "next").then_some(&replacement),
                        command == "all",
                        w,
                        cx,
                    )
                });
                if let Err(message) = result {
                    self.snackbar.show_snackbar(t(message));
                }
            }
            _ => unreachable!(),
        }
        cx.notify();
    }

    pub(crate) fn editor_shortcut(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id) = self.focused_files(window, cx) else {
            return false;
        };
        let Some(editor) = &self.files[&id].editor else {
            return false;
        };
        let mods = key.modifiers;
        let shortcut = (mods.platform || mods.control) && !mods.alt;
        let command = match key.key.as_str() {
            "s" if shortcut && !mods.shift => "save",
            "w" if shortcut && !mods.shift => "close",
            "f" if shortcut => "find",
            "z" if shortcut && mods.shift => "redo",
            "z" if shortcut => "undo",
            "y" if shortcut => "redo",
            "escape" if editor.searching => "find",
            "escape" if !editor.input.read(cx).is_composing() => "close",
            "enter"
                if editor.searching
                    && editor.query.focus_handle(cx).is_focused(window)
                    && !editor.query.read(cx).is_composing() =>
            {
                "next"
            }
            "tab"
                if editor.input.focus_handle(cx).is_focused(window)
                    && mods == Modifiers::default() =>
            {
                use gpui::EntityInputHandler;
                editor
                    .input
                    .update(cx, |i, cx| i.replace_text_in_range(None, "\t", window, cx));
                return true;
            }
            _ => return false,
        };
        self.editor_command(id, command, window, cx);
        true
    }

    pub(super) fn editor_panel(
        &self,
        id: FileId,
        editor: &Editor,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        for input in [&editor.input, &editor.query, &editor.replacement] {
            input.update(cx, |i, _| i.palette = p);
        }
        let dirty = editor.dirty(cx);
        let button = |command: &'static str, label: &'static str, cx: &mut Context<Self>| {
            self.button(
                format!("editor-{command}-{id}"),
                t(label),
                cx,
                move |s, w, cx| s.editor_command(id, command, w, cx),
            )
        };
        let name = format!(
            "{}{}",
            if dirty { "● " } else { "" },
            editor.document.path()
        );
        let mut panel = div()
            .id(("file-editor", id))
            .debug_selector(|| "file-editor".into())
            .track_focus(&self.files[&id].focus)
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .gap_1()
            .p_2()
            .bg(rgb(p.panel))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(if dirty { p.accent } else { p.fg }))
                            .child(name),
                    )
                    .child(if dirty && !editor.saving {
                        button("save", "common.save", cx)
                    } else {
                        self.disabled_file_button(
                            format!("editor-save-{id}"),
                            t(if editor.saving {
                                "editor.saving"
                            } else {
                                "common.save"
                            }),
                        )
                    })
                    .child(button("close", "editor.close", cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(button("undo", "editor.undo", cx))
                    .child(button("redo", "editor.redo", cx))
                    .child(
                        button("find", "editor.find", cx)
                            .when(editor.searching, |d| d.bg(rgb(p.selection))),
                    )
                    .child(
                        button("wrap", "editor.wrap", cx)
                            .when(editor.input.read(cx).wraps(), |d| d.bg(rgb(p.selection))),
                    ),
            );
        if editor.searching {
            panel = panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().min_w(px(100.)).child(editor.query.clone()))
                    .child(button("next", "editor.next", cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(100.))
                            .child(editor.replacement.clone()),
                    )
                    .child(button("replace", "editor.replace", cx))
                    .child(button("all", "editor.replace_all", cx)),
            );
        }
        let error = if editor.input.read(cx).rejected_size() {
            Some(t("editor.unsupported").to_owned())
        } else {
            editor.error.clone()
        };
        panel
            .when_some(error, |d, error| {
                d.child(div().text_sm().text_color(rgb(p.danger)).child(error))
            })
            .child(
                div()
                    .min_h_0()
                    .flex_1()
                    .overflow_hidden()
                    .child(editor.input.clone()),
            )
    }
}

#[cfg(test)]
mod tests;
