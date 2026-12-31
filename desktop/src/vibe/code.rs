use super::*;
pub(super) struct Buffer {
    pub(super) base: VibeDocument,
    pub(super) latest: Option<VibeDocument>,
    pub(super) input: Entity<TextInput>,
    pub(super) editing: bool,
    pub(super) saving: Option<String>,
    find: Entity<TextInput>,
    replace: Entity<TextInput>,
    search: bool,
    compare: bool,
    _watch: Subscription,
}
impl Buffer {
    pub(super) fn dirty(&self, cx: &App) -> bool {
        self.base.text != self.input.read(cx).content.as_ref()
    }
    fn new(doc: &VibeDocument, cx: &mut Context<Desktop>) -> Self {
        let input = cx.new(|cx| {
            let mut t = TextInput::code(&doc.text, cx).with_tab_stop();
            t.read_only = true;
            t
        });
        let watch = cx.observe(&input, |_, _, cx| cx.notify());
        Self {
            base: doc.clone(),
            latest: None,
            input,
            editing: false,
            saving: None,
            find: field(t("editor.find"), cx),
            replace: field(t("editor.replace"), cx),
            search: false,
            compare: false,
            _watch: watch,
        }
    }
}
impl Panel {
    pub(super) fn document(&self) -> (String, String) {
        let k = self.scope();
        let name = self.files.get(&k).cloned().unwrap_or_default();
        (k, name)
    }
    pub(super) fn receive_document(
        &mut self,
        scope: String,
        doc: &VibeDocument,
        s: &VibeHostOverview,
        cx: &mut Context<Desktop>,
    ) {
        let k = (scope.clone(), doc.file.clone());
        if let Some(buf) = self.docs.get_mut(&k) {
            if buf.saving.as_ref().is_some_and(|id| id == &s.ack) {
                buf.base = doc.clone();
                buf.saving = None;
                buf.latest = None;
                buf.editing = false;
                return;
            }
            if buf.base.revision == doc.revision {
                return;
            }
            if buf.editing || buf.dirty(cx) {
                buf.latest = Some(doc.clone());
                buf.saving = None;
                return;
            }
        }
        self.docs.insert(k, Buffer::new(doc, cx));
        self.files.insert(scope, doc.file.clone());
    }
}
impl Desktop {
    pub(crate) fn vibe_scope(&self) -> String {
        self.vibe.scope()
    }
    pub(super) fn open_document(&mut self, name: &str, cx: &mut Context<Self>) {
        let root = self.vibe.state().selected().map(|p| p.path.clone());
        if let Some(path) = preview_link(&root.unwrap_or_default(), name) {
            let id = &self.vibe.here.host;
            let host = if id == local_host::ID {
                Some(self.local_host())
            } else {
                self.local.hosts.iter().find(|h| &h.id == id).cloned()
            };
            if let Some(host) = host {
                self.preview_vibe_file(host, self.vibe.scope(), &path, cx);
            }
            return;
        }
        let v = &mut self.vibe;
        if v.here.screen != Files {
            v.go(Files)
        }
        v.reveal_chat();
        v.docks.left = Some(Explorer::Files);
        v.docks.opened_left = false;
        let key = v.scope();
        if v.docs.contains_key(&(key.clone(), name.into())) {
            v.files.insert(key, name.into());
        }
        self.dispatch(
            self.vibe.state().version,
            json!({"op":"file","name":name}),
            cx,
        );
    }
    pub(super) fn save_vibe(&mut self, cx: &mut Context<Self>) {
        let key = self.vibe.document();
        let Some(doc) = self.vibe.docs.get(&key) else {
            return;
        };
        let i = doc.input.read(cx);
        if self.vibe.switching_page()
            || !doc.editing
            || i.is_composing()
            || !doc.dirty(cx)
            || doc.saving.is_some()
            || doc.latest.is_some()
        {
            return;
        }
        let q = json!({"op":"save","name":key.1,"revision":doc.base.revision,"text":i.content.to_string(),"bom":doc.base.bom,"newline":doc.base.newline});
        if let Some(id) = self.dispatch(self.vibe.state().version, q, cx) {
            self.vibe.docs.get_mut(&key).unwrap().saving = Some(id);
        }
    }
    pub(super) fn discard_vibe(&mut self, q: &Value, cx: &mut Context<Self>) {
        let key = (self.vibe.scope(), text(&q["name"]).to_string());
        let Some(doc) = self.vibe.docs.remove(&key) else {
            return;
        };
        if q["close"] == true {
            if self.vibe.files.get(&key.0) != Some(&key.1) {
                return;
            }
            if let Some(next) = self.vibe.docs.keys().find(|k| k.0 == key.0) {
                self.vibe.files.insert(key.0, next.1.clone());
            } else {
                // The Files page owns the middle even while it has no open documents.
                self.vibe.files.remove(&key.0);
            }
        } else {
            self.vibe.docs.insert(
                key,
                Buffer::new(doc.latest.as_ref().unwrap_or(&doc.base), cx),
            );
        }
    }
    fn close_vibe_doc(&mut self, name: &str, close: bool, cx: &mut Context<Self>) {
        let Some(doc) = self.vibe.docs.get(&(self.vibe.scope(), name.to_owned())) else {
            return;
        };
        if doc.saving.is_some() {
            return;
        }
        let q =
            json!({"op":"discard","name":name,"close":close,"context":t("editor.discard_note")});
        if doc.dirty(cx) {
            self.form(t("editor.discard"), "", q, cx)
        } else {
            self.discard_vibe(&q, cx)
        }
    }
    pub(super) fn file_tree(&self, tool: Explorer, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        let key = v.key();
        let mut tree = column().flex_shrink_0().py_1().gap(px(2.));
        if tool == Explorer::Changes {
            let mut bases = row()
                .flex_wrap()
                .px(px(INSET))
                .pb_1()
                .gap_1()
                .child(self.cmd("v-original", t("vibe.original"), json!({"op":"git"}), cx));
            for w in &v.state().workspaces {
                bases = bases.child(self.cmd(
                    format!("v-workspace-{}", w.id),
                    format!(
                        "{} · {}",
                        w.task.chars().take(6).collect::<String>(),
                        w.base.chars().take(7).collect::<String>()
                    ),
                    json!({"op":"git","workspace":w.id}),
                    cx,
                ));
            }
            tree = tree.child(bases);
            if let Some(git) = v.changes.get(&key) {
                let filter = v.query(cx);
                for (i, file) in git
                    .changes
                    .iter()
                    .enumerate()
                    .filter(|(_, file)| file.name.to_lowercase().contains(&filter))
                {
                    let q = json!({"op":"diff","workspace":git.workspace,"target":git.target,"name":file.name});
                    tree = tree.child(
                        self.vrow(
                            format!("v-diff-{i}"),
                            format!(
                                "{}  {}  +{} −{}",
                                file.status, file.name, file.added, file.removed
                            ),
                            cx,
                            move |s, _, cx| {
                                s.vibe.raised = None;
                                s.vibe.start = None;
                                s.vibe.docks.opened_left = false;
                                s.vibe.go(Changes);
                                s.vibe.reveal_chat();
                                s.dispatch(s.vibe.state().version, q.clone(), cx);
                            },
                        )
                        .w_full(),
                    );
                }
                for (i, m) in git.modules.iter().enumerate() {
                    let path = text(&m["path"]);
                    tree = tree.child(div().px(px(GUTTER)).py_1().child(format!(
                        "{path}\n{} → {}",
                        text(&m["current"]),
                        text(&m["commit"])
                    )));
                    for (field, label, flag) in [
                        ("initialized", "vibe.uninitialized", false),
                        ("dirty", "vibe.dirty", true),
                        ("mismatch", "vibe.mismatch", true),
                        ("conflict", "vibe.conflict", true),
                    ] {
                        if m[field] == flag {
                            tree = tree.child(div().px(px(GUTTER)).child(t(label)));
                        }
                    }
                    let mut actions = row().flex_wrap().px(px(INSET)).pb_1().gap_1();
                    if m["initialized"] == true {
                        actions = actions
                            .child(self.cmd(
                                format!("v-module-{i}"),
                                t("vibe.changes"),
                                json!({"op":"git","target":path}),
                                cx,
                            ))
                            .child(self.ask(
                                format!("v-target-{i}"),
                                t("vibe.target"),
                                t("vibe.message"),
                                json!({"op":"send","target":path}),
                                cx,
                            ));
                    }
                    if m["dirty"] != true
                        && m["conflict"] != true
                        && (m["initialized"] != true || m["mismatch"] == true)
                    {
                        actions=actions.child(self.ask(format!("v-checkout-{i}"),t("vibe.checkout"),"",json!({"op":"module","target":path,"commit":m["commit"],"current":m["current"],"context":format!("{path} → {}",text(&m["commit"]))}),cx));
                    }
                    tree = tree.child(actions);
                }
            }
        } else {
            let filter = v.query(cx);
            if let Some(folder) = v.trees.get(&v.scope()) {
                if folder.folder != "." {
                    let parent = folder.parent.clone();
                    let version = v.state().version;
                    tree = tree.child(
                        self.vbutton(
                            "v-parent".into(),
                            folder.folder.clone().into(),
                            cx,
                            move |s, _, cx| {
                                s.dispatch(version, json!({"op":"file","name":parent}), cx);
                            },
                        )
                        .px(px(GUTTER))
                        .gap(px(6.))
                        .child(UiIcon::ArrowUp.render(self.palette.muted))
                        .child(div().min_w_0().truncate().child(folder.folder.clone())),
                    );
                }
                for (i, item) in folder
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.name.to_lowercase().contains(&filter))
                {
                    let name = item.name.clone();
                    let active = v.document().1 == name;
                    tree = tree.child(
                        self.vbutton(
                            format!("v-entry-{i}").into(),
                            item.name.clone().into(),
                            cx,
                            {
                                let directory = item.directory;
                                move |s, _, cx| {
                                    if directory {
                                        s.dispatch(
                                            s.vibe.state().version,
                                            json!({"op":"file","name":name}),
                                            cx,
                                        );
                                    } else {
                                        s.open_document(&name, cx);
                                    }
                                }
                            },
                        )
                        .w_full()
                        .h(px(32.))
                        .px(px(GUTTER))
                        .gap(px(6.))
                        .when(item.directory, |d| {
                            d.child(UiIcon::Folder.render(self.palette.muted))
                        })
                        .when(!item.directory, |d| d.pl(px(GUTTER + 22.)))
                        .child(
                            div().min_w_0().truncate().child(
                                item.name
                                    .rsplit(['/', '\\'])
                                    .next()
                                    .unwrap_or("")
                                    .to_owned(),
                            ),
                        )
                        .when(active, |d| {
                            d.bg(rgb(self.palette.selection))
                                .text_color(rgb(self.palette.accent))
                        }),
                    );
                }
            }
            if v.here.host != local_host::ID {
                tree = tree.child(
                    fit(self
                        .vbutton("v-sftp".into(), "SFTP".into(), cx, |s, w, cx| {
                            let host = s.vibe.here.host.clone();
                            if let Some(id) = s.host_tab(&host) {
                                s.set_vibe(false, w, cx);
                                s.open_tab_files(id, cx);
                            } else if let Some(host) =
                                s.local.hosts.iter().find(|h| h.id == host).cloned()
                            {
                                s.set_vibe(false, w, cx);
                                s.open_files(host, None, None, None, cx);
                            }
                        })
                        .native_tooltip(t("workspace.open_sftp"))
                        .gap(px(6.))
                        .text_color(rgb(self.palette.accent))
                        .rounded_sm()
                        .px(px(9.))
                        .child(UiIcon::Folder.render(self.palette.accent))
                        .child("SFTP"))
                    .px(px(INSET))
                    .py_2(),
                );
            }
        }
        tree
    }
    pub(super) fn code_view(&self, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        let p = self.palette;
        let key = v.document();
        let mut tabs = self.vstrip("v-docs").when(v.hide_left, |bar| {
            bar.child(self.vicon(
                "v-show-tree",
                UiIcon::Folder,
                t("vibe.open_tree"),
                cx,
                |s, w, cx| s.explore(Explorer::Files, f32::from(w.viewport_size().width), cx),
            ))
        });
        for ((scope, name), d) in &v.docs {
            if scope != &key.0 {
                continue;
            }
            let (n, f) = (name.clone(), name.clone());
            tabs = tabs
                .child(
                    self.vrow(
                        format!("v-doc-{n}"),
                        format!(
                            "{}{}",
                            if d.dirty(cx) { "● " } else { "" },
                            n.rsplit('/').next().unwrap_or("")
                        ),
                        cx,
                        move |s, _, _| {
                            s.vibe.files.insert(s.vibe.scope(), n.clone());
                        },
                    )
                    .max_w(px(240.))
                    .native_tooltip(name.clone())
                    .when(name == &key.1, |d| {
                        d.border_b_2()
                            .border_color(rgb(p.accent))
                            .text_color(rgb(p.accent))
                    }),
                )
                .child(self.vicon(
                    format!("v-close-doc-{f}"),
                    UiIcon::Close,
                    format!("{} {f}", t("common.close")),
                    cx,
                    move |s, _, cx| s.close_vibe_doc(&f, true, cx),
                ));
        }
        let Some(d) = v.docs.get(&key) else {
            return column()
                .debug_selector(|| "v-empty-files".into())
                .flex_1()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    self.vbtn("v-empty-tree", t("vibe.open_tree"), cx, |s, w, cx| {
                        let width = f32::from(w.viewport_size().width);
                        if !s.vibe.left_visible(width) || s.vibe.explorer() != Explorer::Files {
                            s.explore(Explorer::Files, width, cx);
                        } else if let Some(focus) = ["v-entry-0", "v-reload-tree"]
                            .into_iter()
                            .find_map(|id| s.vibe.navigation.rendered_button(&id.into()))
                        {
                            w.focus(&focus);
                            s.vibe.navigation.reveal(Some(focus));
                        }
                    }),
                )
                .child(self.vbtn("v-empty-chat", t("vibe.chat"), cx, |s, _, cx| {
                    s.navigate(Chat, cx);
                }));
        };
        let input = d.input.clone();
        input.update(cx, |i, _| {
            i.palette = p;
            let workspace = &v.tabs.workspace;
            let still = v.navigation.still.get();
            if still.is_none() || !v.tabs.repeats_file(&v.here) {
                let group = still
                    .and_then(|tab| workspace.group_for(tab))
                    .unwrap_or(workspace.active);
                i.editor_group(group, |id| workspace.groups.contains_key(&id));
            }
            i.read_only = !d.editing || d.saving.is_some()
        });
        let (selection, line, col) = input.read(cx).selection();
        let has_selection = !selection.is_empty();
        let mut toolbar = self.vstrip("v-editor-actions").child(
            div().text_color(rgb(p.accent)).child(t(if d.editing {
                "vibe.edit"
            } else {
                "vibe.read"
            })),
        );
        let name = key.1.clone();
        if d.editing {
            toolbar = toolbar
                .child(
                    self.vbtn(
                        "v-doc-save",
                        t(if d.saving.is_some() {
                            "editor.saving"
                        } else {
                            "common.save"
                        }),
                        cx,
                        |s, _, cx| s.save_vibe(cx),
                    )
                    .bg(rgb(p.selection)),
                )
                .child(
                    self.vbtn("v-doc-cancel", t("vibe.cancel"), cx, move |s, _, cx| {
                        s.close_vibe_doc(&name, false, cx)
                    }),
                );
            toolbar = toolbar.child(separator(p));
            for (redo, label) in [(false, "editor.undo"), (true, "editor.redo")] {
                let i = input.clone();
                toolbar = toolbar.child(self.vicon(
                    format!("v-hist-{redo}"),
                    if redo { UiIcon::Redo } else { UiIcon::Undo },
                    t(label),
                    cx,
                    move |_, _, cx| i.update(cx, |i, cx| i.history(redo, cx)),
                ));
            }
        } else if d.base.editable {
            toolbar = toolbar.child(
                self.vbtn("v-doc-edit", t("common.edit"), cx, |s, w, cx| {
                    if let Some(d) = s.vibe.docs.get_mut(&s.vibe.document()) {
                        d.editing = true;
                        w.focus(&d.input.focus_handle(cx));
                    }
                })
                .bg(rgb(p.selection)),
            );
        }
        toolbar = toolbar.child(separator(p));
        let i = input.clone();
        for (code, id, label) in [
            (false, "v-reference-lines", "vibe.reference_lines"),
            (true, "v-attach-code", "vibe.attach"),
        ] {
            if code && !has_selection {
                continue;
            }
            let file = key.clone();
            let chat = v.key();
            toolbar = toolbar.child(self.vbtn(id, t(label), cx, move |s, _, cx| {
                if file != s.vibe.document() || chat != s.vibe.key() {
                    return;
                }
                let Some(doc) = s.vibe.docs.get(&file) else {
                    return;
                };
                let input = doc.input.read(cx);
                let (selected, first, _) = input.selection();
                if input.is_composing() || (code && selected.is_empty()) {
                    return;
                }
                let snippet = references::lines(&file.1, first, selected, code);
                s.append_draft(&snippet, cx);
            }));
        }
        toolbar = toolbar
            .child(separator(p))
            .child(
                self.vicon(
                    "v-doc-search",
                    UiIcon::Search,
                    t("editor.find"),
                    cx,
                    |s, w, cx| {
                        if let Some(d) = s.vibe.docs.get_mut(&s.vibe.document()) {
                            d.search = !d.search;
                            w.focus(&d.find.focus_handle(cx));
                        }
                    },
                )
                .when(d.search, |b| b.bg(rgb(p.selection))),
            )
            .child(
                self.vicon(
                    "v-doc-wrap",
                    UiIcon::Wrap,
                    t("editor.wrap"),
                    cx,
                    move |_, _, cx| i.update(cx, |i, cx| i.toggle_wrap(cx)),
                )
                .when(input.read(cx).wraps(), |b| b.bg(rgb(p.selection))),
            )
            .child(self.cmd(
                "v-doc-refresh",
                t("vibe.refresh"),
                json!({"op":"file","name":key.1}),
                cx,
            ));
        let mut body = column().flex_1().child(tabs).child(toolbar);
        if d.search {
            let mut tools = self.vstrip("v-search-bar");
            for i in [&d.find, &d.replace] {
                i.update(cx, |i, _| i.palette = p);
            }
            tools = tools.child(div().w(px(124.)).child(self.page_input(&d.find)));
            if d.editing {
                tools = tools.child(div().w(px(115.)).child(self.page_input(&d.replace)));
            }
            for (n, label) in [
                "editor.next",
                "vibe.line",
                "editor.replace",
                "editor.replace_all",
            ]
            .iter()
            .enumerate()
            {
                if n > 1 && !d.editing {
                    continue;
                }
                let (f, r, i) = (d.find.clone(), d.replace.clone(), d.input.clone());
                tools = tools.child(self.vbtn(
                    format!("v-replace-{n}"),
                    t(label),
                    cx,
                    move |s, w, cx| {
                        let (q, repl) = (f.read(cx).content.clone(), r.read(cx).content.clone());
                        if n == 1 {
                            if let Ok(line) = q.parse() {
                                i.update(cx, |i, cx| i.go_to_line(line, cx));
                            }
                        } else if let Err(err) = i.update(cx, |i, cx| {
                            i.find_replace(&q, (n > 1).then_some(repl.as_ref()), n == 3, w, cx)
                        }) {
                            s.snackbar.show_snackbar(t(err));
                        }
                    },
                ));
            }
            body = body.child(tools);
        }
        if let Some(latest) = &d.latest {
            let copy = input.read(cx).content.to_string();
            let file = key.1.clone();
            body = body
                .child(div().text_color(rgb(p.caution)).child(t("vibe.changed")))
                .child(
                    self.vstrip("v-conflict")
                        .child(self.vbtn("v-compare", t("vibe.compare"), cx, |s, _, _| {
                            if let Some(d) = s.vibe.docs.get_mut(&s.vibe.document()) {
                                d.compare = !d.compare
                            }
                        }))
                        .child(self.vbtn("v-copy", t("vibe.copy"), cx, move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                        }))
                        .child(
                            self.vbtn("v-reload", t("vibe.reload"), cx, move |s, _, cx| {
                                s.close_vibe_doc(&file, false, cx)
                            }),
                        ),
                );
            if d.compare {
                let mut compare = self.vibe.list("v-comparison");
                for (label, body) in [
                    ("vibe.original", &d.base.text),
                    ("vibe.mine", &input.read(cx).content.to_string()),
                    ("vibe.latest", &latest.text),
                ] {
                    compare = compare
                        .child(div().text_color(rgb(p.accent)).child(t(label)))
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(platform::TERMINAL_FONT)
                                .child(body.clone()),
                        );
                }
                return body.child(compare);
            }
        }
        let status = format!(
            "{}   Ln {line}, Col {col}    UTF-8  {}   {}",
            key.1,
            d.base.newline,
            if d.dirty(cx) { t("editor.unsaved") } else { "" }
        );
        let input = self.page_input(&input);
        body.child(div().flex_1().min_h_0().child(input)).child(
            div()
                .w_full()
                .overflow_hidden()
                .whitespace_nowrap()
                .px(px(GUTTER))
                .py_1()
                .bg(rgb(p.panel))
                .text_color(rgb(p.muted))
                .text_size(px(12.))
                .child(status),
        )
    }
    fn append_draft(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if self.vibe.requested.is_some()
            || self.vibe.here.project != self.vibe.state().project
            || self.vibe.here.conversation != self.vibe.state().conversation
        {
            return false;
        }
        let draft = self.composer(cx);
        if draft.read(cx).is_composing() {
            return false;
        }
        draft.update(cx, |i, cx| {
            let mut range = i.selection_range();
            if text.ends_with(' ') && i.content[range.end..].starts_with(' ') {
                range.end += 1;
            }
            i.replace_range(range, text, cx)
        });
        self.vibe.reference = None;
        if matches!(self.vibe.here.screen, Files | Changes) {
            self.vibe.reveal_chat();
        } else if self.vibe.here.screen != Chat {
            self.vibe.go(Chat);
        }
        true
    }
    pub(super) fn add_comment(&mut self, q: &Value, _: &mut Context<Self>) {
        let key = self.vibe.key();
        if let Ok(mut comment) = serde_json::from_value::<VibeReviewComment>(q["comment"].clone()) {
            comment.body = text(&q["text"]).to_owned();
            self.vibe.comments.entry(key).or_default().push(comment);
            self.vibe.start = None;
        }
    }
    pub(super) fn review_view(&self, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        let key = v.key();
        let p = self.palette;
        let mut body = column().flex_1();
        let Some(git) = v.changes.get(&key) else {
            return body.child(t("vibe.changes"));
        };
        let mut bar = self
            .vstrip("v-review-bar")
            .child(self.cmd(
                "v-recheck",
                t("vibe.recheck"),
                json!({"op":"git","workspace":git.workspace,"target":git.target}),
                cx,
            ))
            .child(self.vbtn(
                "v-split",
                t(if v.split {
                    "vibe.unified"
                } else {
                    "vibe.split"
                }),
                cx,
                |s, _, _| s.vibe.split = !s.vibe.split,
            ));
        let work = v.state().workspaces.iter().find(|w| w.id == git.workspace);
        if let Some(w) = work.filter(|w| w.status == "review") {
            bar = bar.child(
                self.ask(
                    "v-apply",
                    t("vibe.apply_all"),
                    "",
                    json!({"op":"apply","workspace":w.id,"digest":w.digest,"context":w.path}),
                    cx,
                )
                .bg(rgb(p.selection)),
            );
        }
        body = body.child(bar);
        let Some(d) = v
            .diff
            .get(&key)
            .filter(|d| d.workspace == git.workspace && d.target == git.target)
        else {
            return body.child(
                self.vibe
                    .list("v-choose-change")
                    .child(self.file_tree(Explorer::Changes, cx)),
            );
        };
        body = body.child(
            div()
                .w_full()
                .overflow_hidden()
                .whitespace_nowrap()
                .px(px(GUTTER))
                .py_1()
                .child(format!(
                    "{}   {}",
                    d.file,
                    git.base.chars().take(8).collect::<String>()
                )),
        );
        let mut diff = self.vibe.list("v-diff-lines");
        for (i, line) in d.lines.iter().enumerate() {
            let color = match line.kind.as_str() {
                "+" => p.accent,
                "-" => p.danger,
                "meta" => p.muted,
                _ => p.fg,
            };
            let n = |v: Option<u32>| v.map(|n| n.to_string()).unwrap_or_default();
            let label = format!("{:>4} {:>4}  {}", n(line.old), n(line.new), line.text);
            let mut block = self
                .vrow(
                    format!("v-line-{i}"),
                    if v.split { String::new() } else { label },
                    cx,
                    move |s, _, _| {
                        if let Some(d) = s.vibe.diff.get(&s.vibe.key())
                            && let Some(line) = d.lines.get(i)
                            && line.kind != "meta"
                        {
                            let begin = match &s.vibe.start {
                                Some((a, b, version))
                                    if a == b
                                        && version == &d.digest
                                        && ((d.lines[*a].new.is_some() && line.new.is_some())
                                            || (d.lines[*a].old.is_some()
                                                && line.old.is_some())) =>
                                {
                                    *a
                                }
                                _ => i,
                            };
                            s.vibe.start = Some((begin.min(i), begin.max(i), d.digest.clone()));
                        }
                    },
                )
                .font_family(platform::TERMINAL_FONT)
                .h(px(CONTROL_HEIGHT))
                .text_size(px(12.))
                .w_full()
                .text_color(rgb(color))
                .when(line.kind == "+", |x| x.bg(rgb(p.selection)))
                .when(line.kind == "-", |x| {
                    x.bg(rgb(dgl_core::accent::blend(p.danger, p.bg, 0.12)))
                })
                .when(
                    v.start.as_ref().is_some_and(|(a, b, digest)| {
                        digest == &d.digest && (*a..=*b).contains(&i)
                    }),
                    |x| {
                        x.border_l_2()
                            .border_color(rgb(p.accent))
                            .bg(rgb(p.selection))
                    },
                );
            if v.split {
                for number in [line.old, line.new] {
                    block = block.child(div().flex_1().truncate().child(
                        if number.is_some() || line.kind == "meta" {
                            format!("{:>4} {}", n(number), line.text)
                        } else {
                            String::new()
                        },
                    ));
                }
            }
            diff = diff.child(block);
        }
        body = body.child(diff);
        if let Some((a, b, digest)) = &v.start
            && digest == &d.digest
            && let Some(lines) = d.lines.get(*a..=*b)
        {
            let (first, last) = (&lines[0], &lines[lines.len() - 1]);
            let new = first.new.is_some() && last.new.is_some();
            let position = |l: &VibeDiffLine| if new { l.new } else { l.old };
            if let (Some(start), Some(end)) = (position(first), position(last)) {
                let context = lines
                    .iter()
                    .filter(|l| position(l).is_some())
                    .map(|l| l.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
                    .chars()
                    .take(4096)
                    .collect::<String>();
                let comment = VibeReviewComment {
                    file: d.file.clone(),
                    workspace: d.workspace.clone(),
                    task: work.map(|w| w.task.clone()).unwrap_or_default(),
                    digest: d.digest.clone(),
                    side: if new { "new" } else { "old" }.into(),
                    start,
                    end,
                    context,
                    body: String::new(),
                };
                body=body.child(self.vstrip("v-range").child(self.ask("v-opinion",t("vibe.comment"),t("vibe.comment"),
                    json!({"op":"comment","context":format!("{}:{start}–{end}",d.file),"comment":comment}),cx))
                    .child(title(format!("{start}–{end}   {}",t("vibe.range"))))
                    .child(self.vicon("v-clear-range",UiIcon::Close,t("vibe.cancel"),cx,|s,_,_|s.vibe.start=None)));
            }
        }
        if let Some(notes) = v.comments.get(&key).filter(|v| !v.is_empty()) {
            let mut feedback = String::new();
            for c in notes {
                feedback.push_str(&format!(
                    "{} {}:{}-{} ({}, {}, {})\n{}\n{}\n",
                    if c.file == d.file && c.workspace == d.workspace && c.digest != d.digest {
                        t("vibe.outdated")
                    } else {
                        ""
                    },
                    c.file,
                    c.start,
                    c.end,
                    c.side,
                    c.task,
                    c.digest,
                    c.context,
                    c.body
                ));
            }
            body = body.child(
                self.vstrip("v-feedback")
                    .child(title(format!("{} · {}", t("vibe.comment"), notes.len())))
                    .child(self.vbtn(
                        "v-feedback-chat",
                        t("vibe.feedback"),
                        cx,
                        move |s, _, cx| {
                            if s.append_draft(&feedback, cx) {
                                s.vibe.comments.remove(&key);
                            }
                        },
                    )),
            );
        }
        body
    }
}
