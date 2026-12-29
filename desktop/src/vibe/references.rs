//! Only a project listing leaves the host. The query and edit stay in the composer.
use super::*;
use std::ops::Range;

#[derive(PartialEq, Clone)]
struct Token {
    range: Range<usize>,
    query: String,
}

fn boundary(c: char) -> bool {
    c.is_whitespace() || "([{".contains(c)
}

fn token(input: &TextInput) -> Option<Token> {
    let selection = input.selection_range();
    if !selection.is_empty() || input.is_composing() {
        return None;
    }
    let prefix = &input.content[..selection.start];
    let start = prefix.rfind('@')?;
    if prefix[..start]
        .chars()
        .next_back()
        .is_some_and(|c| !boundary(c))
    {
        return None;
    }
    let raw = &prefix[start + 1..];
    let query = raw.strip_prefix('"').unwrap_or(raw);
    if query.len() > 4096
        || query.contains(['"', '\n', '\r', '\t'])
        || (!raw.starts_with('"') && (query.contains('#') || query.contains(char::is_whitespace)))
    {
        return None;
    }
    Some(Token {
        range: start..selection.start,
        query: query.to_lowercase(),
    })
}

fn reference(name: &str) -> String {
    if name.contains(char::is_whitespace) || name.contains(['"', '#', '@']) {
        format!("@{}", serde_json::to_string(name).unwrap())
    } else {
        format!("@{name}")
    }
}

pub(super) fn lines(name: &str, first: usize, selected: &str, code: bool) -> String {
    let last = first
        + selected
            .strip_suffix('\n')
            .unwrap_or(selected)
            .matches('\n')
            .count();
    let mut value = format!("{}#L{first}", reference(name));
    if last > first {
        value.push_str(&format!("-L{last}"));
    }
    if code {
        value.push('\n');
        value.push_str(selected);
        if !value.ends_with('\n') {
            value.push('\n');
        }
    } else {
        value.push(' ');
    }
    value
}

pub(super) struct Search {
    key: String,
    token: Token,
    id: Option<String>,
    restore: Option<(SharedString, Range<usize>, bool)>,
    matches: Vec<String>,
    ready: bool,
    index: usize,
}

impl Desktop {
    pub(super) fn composer(&mut self, cx: &mut Context<Self>) -> Entity<TextInput> {
        self.draft(self.vibe.key(), cx)
    }

    pub(super) fn draft(&mut self, key: String, cx: &mut Context<Self>) -> Entity<TextInput> {
        self.vibe
            .drafts
            .entry(key.clone())
            .or_insert_with(|| {
                let draft = cx.new(TextInput::vibe);
                cx.observe(&draft, move |s, field, cx| {
                    if key != s.vibe.key() || s.vibe.switching_page() {
                        return;
                    }
                    let i = field.read(cx);
                    if !i.is_composing() {
                        s.track_token(token(i));
                    }
                    cx.notify();
                })
                .detach();
                draft
            })
            .clone()
    }

    fn track_token(&mut self, next: Option<Token>) {
        let Some(token) = next else {
            self.vibe.reference = None;
            return;
        };
        let key = self.vibe.key();
        let old = self
            .vibe
            .reference
            .take()
            .filter(|s| s.key == key && s.token.range.start == token.range.start);
        if old.as_ref().is_some_and(|s| s.token == token) {
            self.vibe.reference = old;
            return;
        }
        self.vibe.reference = Some(Search {
            key,
            token,
            id: old.and_then(|s| s.id),
            restore: None,
            index: 0,
            ready: false,
            matches: Vec::new(),
        });
    }

    pub(super) fn start_reference(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let draft = self.composer(cx);
        let i = draft.read(cx);
        if i.is_composing() {
            return;
        }
        if let Some(active) = token(i) {
            self.track_token(Some(active));
        } else {
            let range = i.selection_range();
            let restore = (
                i.content.clone(),
                range.clone(),
                i.cursor_offset() < range.end,
            );
            let marker = if i.content[..range.start]
                .chars()
                .next_back()
                .is_none_or(boundary)
            {
                "@"
            } else {
                " @"
            };
            draft.update(cx, |i, cx| i.replace_range(range, marker, cx));
            self.track_token(token(draft.read(cx)));
            if let Some(search) = &mut self.vibe.reference {
                search.restore = Some(restore);
            }
        }
        w.focus(&draft.focus_handle(cx));
        cx.notify();
    }

    fn load_references(&mut self, cx: &mut Context<Self>) {
        let v = &self.vibe;
        let state = v.state();
        if v.reference
            .as_ref()
            .is_none_or(|r| r.key != v.key() || r.id.is_some())
            || v.switching_page()
            || state.busy
            || !state.connected
            || !state.installed
        {
            return;
        }
        let id = self.dispatch(state.version, json!({"op":"references"}), cx);
        if let Some(search) = &mut self.vibe.reference {
            search.id = Some(id.unwrap_or_default());
        }
        cx.notify();
    }

    pub(super) fn composer_accepts_key(&self, w: &Window, cx: &App) -> bool {
        self.dialog.is_none()
            && !self.vibe.switching_page()
            && matches!(self.vibe.setup, None | Some(EditDraft))
            && self.vibe.prompt.is_none()
            && self.vibe.drafts.get(&self.vibe.key()).is_some_and(|draft| {
                draft.focus_handle(cx).is_focused(w) && !draft.read(cx).is_composing()
            })
    }

    pub(super) fn reference_key(
        &mut self,
        key: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.composer_accepts_key(w, cx) && self.reference_action(key, w, cx)
    }

    fn reference_action(&mut self, action: &str, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let v = &self.vibe;
        let Some(search) = &v.reference else {
            return false;
        };
        let Some(draft) = v.drafts.get(&search.key).cloned() else {
            return false;
        };
        if v.key() != search.key
            || v.switching_page()
            || token(draft.read(cx)).as_ref() != Some(&search.token)
        {
            return false;
        }
        let count = search.matches.len();
        if action == "escape" {
            let old = self.vibe.reference.take().unwrap();
            if let Some((content, range, reversed)) = old.restore {
                draft.update(cx, |i, cx| {
                    i.set_content(&content, cx);
                    i.restore_selection(range, reversed, cx);
                });
            }
        } else if count == 0
            || !v.state().connected
            || v.state().references.as_ref().map(|r| &r.id) != search.id.as_ref()
        {
            return false;
        } else if action == "up" || action == "down" {
            let offset = if action == "up" { count - 1 } else { 1 };
            self.vibe.reference.as_mut().unwrap().index = (search.index + offset) % count;
        } else {
            let mut range = search.token.range.clone();
            let value = format!("{} ", reference(&search.matches[search.index]));
            if draft.read(cx).content[range.end..].starts_with(' ') {
                range.end += 1;
            }
            self.vibe.reference = None;
            draft.update(cx, |i, cx| i.replace_range(range, &value, cx));
        }
        w.focus(&draft.focus_handle(cx));
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
        true
    }

    pub(super) fn reference_view(
        &mut self,
        draft: Entity<TextInput>,
        height: Option<f32>,
        cx: &mut Context<Self>,
    ) -> Div {
        let live = self.vibe.navigation.still.get().is_none();
        // The same input occupies either the resizable inline row or the dialog.
        let field = div()
            .w_full()
            .min_h(px(activity::DRAFT_MIN))
            .child(self.page_input(&draft));
        let (mut area, field) = match height {
            Some(height) => (column().w_full(), field.h(px(height))),
            None => (column().flex_1(), field.flex_1()),
        };
        if live {
            area = area
                .key_context("VibeComposer")
                .capture_action(cx.listener(|s, _: &crate::text_input::Up, w, cx| {
                    s.reference_key("up", w, cx);
                }))
                .capture_action(cx.listener(|s, _: &crate::text_input::Down, w, cx| {
                    s.reference_key("down", w, cx);
                }))
                .capture_action(cx.listener(|s, _: &crate::text_input::Newline, w, cx| {
                    if !s.composer_accepts_key(w, cx) || s.reference_action("enter", w, cx) {
                        return;
                    }
                    if s.local.preferences.vibe_enter_sends {
                        s.send_vibe(cx);
                        cx.notify();
                        // Even a blocked send must not insert a newline.
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                }));
        }
        let key = self.vibe.key();
        let Some(search) = self
            .vibe
            .reference
            .as_mut()
            .filter(|s| s.key == key && !draft.read(cx).is_composing())
        else {
            return area.child(field);
        };
        let state = &self.vibe.hosts[&self.vibe.here.host];
        if live && search.id.is_none() && state.connected && !state.busy && state.installed {
            let view = cx.entity();
            cx.defer(move |cx| view.update(cx, |s, cx| s.load_references(cx)));
        }
        let result = state
            .references
            .as_ref()
            .filter(|r| Some(&r.id) == search.id.as_ref());
        if let Some(r) = result.filter(|r| live && !r.loading && !search.ready) {
            search.matches = r
                .paths
                .iter()
                .filter(|n| n.to_lowercase().contains(&search.token.query))
                .cloned()
                .collect();
            search.ready = true;
        }
        let id = search.id.clone();
        let active = search.matches.get(search.index).cloned();
        let count = search.matches.len();
        let index = search.index;
        let active_token = search.token.clone();
        let mut bar = row().w_full().bg(rgb(self.palette.panel));
        if let Some(name) = active.filter(|_| result.is_some()) {
            for (button, label, action) in [
                ("v-ref-prev", "↑".to_owned(), "up"),
                ("v-ref-next", "↓".to_owned(), "down"),
                ("v-ref-pick", name, "enter"),
            ] {
                let expected = id.clone();
                let expected_token = active_token.clone();
                let activate = move |s: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                    if s.vibe.reference.as_ref().is_some_and(|r| {
                        r.id == expected && r.index == index && r.token == expected_token
                    }) {
                        s.reference_action(action, w, cx);
                    }
                };
                let control = if action == "enter" {
                    self.vbutton(button.into(), label.clone().into(), cx, activate)
                        .flex_1()
                        .min_w_0()
                        .bg(rgb(self.palette.selection))
                        .child(
                            div()
                                .id(("v-ref-path", index))
                                .min_w_0()
                                .overflow_x_scroll()
                                .child(div().whitespace_nowrap().child(label)),
                        )
                } else {
                    let (icon, tip) = if action == "up" {
                        (UiIcon::ArrowUp, "vibe.previous")
                    } else {
                        (UiIcon::ArrowDown, "vibe.forward")
                    };
                    self.vicon(button, icon, t(tip), cx, activate)
                };
                bar = bar.child(control);
            }
            bar = bar.child(
                div()
                    .text_size(px(11.))
                    .child(format!("{}/{}", index + 1, count)),
            );
        } else {
            let status = if id.as_deref() == Some("") || result.is_some_and(|r| r.failed) {
                t("vibe.stale")
            } else if result.is_none_or(|r| r.loading) {
                "…"
            } else {
                t("vibe.reference_empty")
            };
            bar = bar.child(title(status));
        }
        if result.is_some_and(|r| r.truncated) {
            area = area.child(div().text_size(px(11.)).child(t("vibe.reference_partial")));
        }
        area.child(
            bar.child(self.vbtn("v-ref-cancel", t("vibe.cancel"), cx, |s, w, cx| {
                s.reference_action("escape", w, cx);
            })),
        )
        .child(field)
    }
}
