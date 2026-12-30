//! Compare the two project setups locally. Only the final action submits a request.
use super::*;

#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq)]
struct Target {
    host: String,
    project: String,
    connection: (u64, u64),
}

enum Step {
    Comparing,
    Rechecking,
    Saving(String),
    Stale,
    Failed(String),
}

impl Step {
    fn ended(&self) -> bool {
        matches!(self, Self::Stale | Self::Failed(_))
    }
}

pub(super) struct Review {
    target: Target,
    source: VibeImport,
    step: Step,
}

impl Panel {
    fn import_target(&self) -> Option<Target> {
        let state = self.state();
        if !state.connected
            || !state.installed
            || self.target_host() != self.here.host
            || state.project != self.here.project
            || state.conversation != self.here.conversation
            || self.requested.is_some()
            || self.selecting.is_some()
        {
            return None;
        }
        let connection = match self.connections.get(&self.here.host) {
            Some(conn) => {
                let live = conn.state();
                if !live.browses_sessions() {
                    return None;
                }
                (live.handle, live.generation.connection)
            }
            #[cfg(debug_assertions)]
            None if self.sample => (0, 0),
            None => return None,
        };
        Some(Target {
            host: self.here.host.clone(),
            project: state.selected()?.id.clone(),
            connection,
        })
    }

    fn import_checking(&self) -> bool {
        self.connections
            .get(&self.here.host)
            .is_some_and(|conn| conn.state().checking)
    }

    // A connection check can end without changing the board version. Read it once in full.
    pub(super) fn rechecking_import(&self, host: &str) -> bool {
        self.import.as_ref().is_some_and(|r| {
            r.target.host == host && matches!(r.step, Step::Rechecking) && !self.import_checking()
        })
    }

    // Versions are monotonic within one connection. A disconnect resets the cache to zero.
    pub(super) fn outdated_import_reply(&self, host: &str, next: &VibeHostOverview) -> bool {
        self.import.as_ref().is_some_and(|review| {
            let version = self.host_state(host).version;
            host == review.target.host
                && next.connected
                && (next.version < version
                    || next.version == version && !self.rechecking_import(host))
        })
    }

    pub(super) fn refresh_import(&mut self, host: &str) {
        let Some(mut review) = self
            .import
            .take_if(|r| r.target.host == host && !r.step.ended())
        else {
            return;
        };
        let state = self.state();
        let was_ready = review.source.ready;
        if self.import_target().as_ref() != Some(&review.target) {
            review.step = if matches!(review.step, Step::Saving(_)) {
                Step::Failed(t("vibe.uncertain").into())
            } else {
                Step::Stale
            };
        } else {
            match &review.step {
                Step::Saving(id) if !state.busy => {
                    if state.ack == *id && state.error.is_empty() {
                        self.finish_import();
                        return;
                    }
                    review.step = Step::Failed(if state.error.is_empty() {
                        t("vibe.uncertain").into()
                    } else {
                        state.error.clone()
                    });
                }
                Step::Comparing | Step::Rechecking => {
                    let shown = &mut review.source;
                    if let Some(latest) = state.imports.iter().find(|source| {
                        source.project == shown.project && source.token == shown.token
                    }) {
                        // Discovery may finish without changing either side of the comparison.
                        shown.ready = latest.ready;
                        shown.notice.clone_from(&latest.notice);
                        for (row, update) in shown.items.iter_mut().zip(&latest.items) {
                            row.error.clone_from(&update.error);
                        }
                        if !self.import_checking() {
                            review.step = Step::Comparing;
                        }
                    } else {
                        review.step = Step::Stale;
                    }
                }
                _ => {}
            }
        }
        // Reveal a new blocking notice even if the user was reading the last row.
        if review.step.ended() || was_ready && !review.source.ready {
            self.navigation.reset_scroll("v-import-list");
        }
        self.import = Some(review);
    }

    pub(super) fn import_saving(&self) -> bool {
        self.import
            .as_ref()
            .is_some_and(|r| matches!(r.step, Step::Saving(_)))
    }

    pub(super) fn import_not_ready(&mut self) {
        // No receipt. Wait for the next overview's validation before allowing another click.
        if let Some(review) = &mut self.import {
            review.step = Step::Rechecking;
            self.tick = 0;
        }
    }

    fn finish_import(&mut self) {
        self.open_setup(Settings);
        if self.setup == Some(Settings) {
            self.restore_control = Some("v-import-project".into());
        }
    }

    pub(super) fn back_import(&mut self) {
        if self.import_saving() {
            self.close_setup();
            return;
        }
        if let Some(review) = self.import.take() {
            self.navigation.reset_scroll("v-import-list");
            let id = review.source.project;
            self.restore_control = Some(format!("v-import-from-{id}").into());
        } else {
            self.finish_import();
        }
    }

    fn import_notice<'a>(&self, review: &'a Review) -> &'a str {
        match &review.step {
            Step::Failed(reason) => reason,
            _ if !self.state().connected => t("vibe.offline"),
            Step::Stale => t("vibe.stale"),
            _ if self.import_target().as_ref() != Some(&review.target) => t("vibe.stale"),
            _ if !review.source.notice.is_empty() => &review.source.notice,
            Step::Rechecking => t("vibe.busy"),
            Step::Comparing if self.state().busy || self.import_checking() => t("vibe.busy"),
            _ => "",
        }
    }

    fn can_apply(&self, review: &Review) -> bool {
        self.setup == Some(ImportSettings)
            && matches!(review.step, Step::Comparing)
            && review.source.ready
            && !self.state().busy
            && !self.import_checking()
            && self.import_target().as_ref() == Some(&review.target)
    }
}

impl Desktop {
    fn apply_import(&mut self, target: &Target, token: &str, cx: &mut Context<Self>) {
        let v = &self.vibe;
        let Some(review) = &v.import else { return };
        if &review.target != target || review.source.token != token || !v.can_apply(review) {
            return;
        }
        let q = json!({
            "op":"importSettings", "source":review.source.project, "token":token, "confirmed":true
        });
        // Unrelated changes can advance the version while the preview stays valid.
        let receipt = self.dispatch(v.state().version, q, cx);
        if let Some(review) = &mut self.vibe.import {
            if let Some(id) = receipt {
                review.step = Step::Saving(id);
            } else {
                if matches!(review.step, Step::Comparing) {
                    review.step = Step::Stale;
                }
                self.vibe.navigation.reset_scroll("v-import-list");
            }
        }
    }

    fn choose_import(&mut self, target: &Target, id: &str, token: &str) {
        let v = &mut self.vibe;
        if v.setup != Some(ImportSettings)
            || v.import.is_some()
            || v.import_target().as_ref() != Some(target)
        {
            return;
        }
        let Some(source) = v
            .state()
            .imports
            .iter()
            .find(|p| p.project == id && p.token == token)
        else {
            self.snackbar.show_snackbar(t("vibe.stale"));
            return;
        };
        v.import = Some(Review {
            target: target.clone(),
            source: source.clone(),
            step: Step::Comparing,
        });
        v.navigation.reset_scroll("v-import-list");
        v.restore_control = Some("v-import-source".into());
    }

    pub(super) fn import_settings(&self, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        let p = self.palette;
        // Register controls in the same order in which they appear in the focus ring.
        let body = self.import_list(cx);
        let mut footer = row()
            .flex_wrap()
            .justify_end()
            .px(px(GUTTER))
            .py_2()
            .border_t_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.panel));
        if v.import_saving() {
            footer = footer.child(t("agent.saving"));
        } else {
            footer = footer.child(
                self.vbtn("v-import-cancel", t("vibe.cancel"), cx, |s, _, _| {
                    s.vibe.finish_import();
                }),
            );
            if let Some(review) = &v.import {
                let label = t("vibe.import_apply");
                if v.can_apply(review) {
                    let token = review.source.token.clone();
                    let target = review.target.clone();
                    footer = footer.child(agents::primary(
                        self.vbtn("v-import-apply", label, cx, move |s, _, cx| {
                            s.apply_import(&target, &token, cx);
                        }),
                        p,
                    ));
                } else {
                    footer = footer.child(agents::inactive(label, p));
                }
            }
        }
        column().flex_1().child(body).child(footer)
    }

    fn import_list(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let v = &self.vibe;
        let p = self.palette;
        let state = v.state();
        let list = v
            .list("v-import-list")
            .p(px(GUTTER))
            .gap_2()
            .text_size(px(13.));
        let note = div()
            .flex_shrink_0()
            .text_color(rgb(p.muted))
            .child(t("vibe.import_note"));
        if let Some(review) = &v.import {
            let source = &review.source;
            let notice = v.import_notice(review);
            let mut spoken = format!(
                "{}  {}  {}  {notice}",
                t("common.back"),
                source.name,
                source.path
            );
            let rows = source
                .items
                .iter()
                .enumerate()
                .map(|(i, item)| comparison(p, i, item, &mut spoken))
                .collect::<Vec<_>>();
            let list = if v.import_saving() {
                list.child(row().child(identity(source, p)))
            } else {
                list.child(
                    self.vbutton("v-import-source".into(), spoken.into(), cx, |s, _, _| {
                        s.vibe.back_import();
                    })
                    .h_auto()
                    .p_2()
                    .rounded_sm()
                    .bg(rgb(p.panel))
                    .child(identity(source, p))
                    .child(UiIcon::ChevronDown.render(p.muted)),
                )
            };
            return list
                // The settings panel already displays a current host error.
                .when(!notice.is_empty() && notice != state.error, |list| {
                    list.child(
                        div()
                            .debug_selector(|| "v-import-notice".into())
                            .flex_shrink_0()
                            .text_color(rgb(p.caution))
                            .child(notice.to_owned()),
                    )
                })
                .child(note)
                .children(rows);
        }
        let Some(target) = v.import_target() else {
            return list.child(t(if state.connected {
                "vibe.stale"
            } else {
                "vibe.offline"
            }));
        };
        if state.imports.is_empty() {
            return list.child(
                div()
                    .debug_selector(|| "v-import-empty".into())
                    .child(t("vibe.import_empty")),
            );
        }
        list.child(note)
            .children(state.imports.iter().map(|source| {
                let target = target.clone();
                let id = source.project.clone();
                let token = source.token.clone();
                self.vbutton(
                    format!("v-import-from-{id}").into(),
                    format!("{}  {}", source.name, source.path).into(),
                    cx,
                    move |s, _, _| s.choose_import(&target, &id, &token),
                )
                .h_auto()
                .p_2()
                .rounded_sm()
                .bg(rgb(p.panel))
                .child(identity(source, p))
                .child(UiIcon::ChevronRight.render(p.muted))
            }))
    }
}

fn identity(source: &VibeImport, p: theme::Palette) -> Div {
    column()
        .flex_1()
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(source.name.clone()),
        )
        .child(div().text_color(rgb(p.muted)).child(source.path.clone()))
}

fn value_label(value: &Value) -> String {
    if let Some(n) = value.as_u64()
        && let Some((name, _)) = team::LEVELS.get(n as usize)
    {
        return format!("{n}  {}", t(name));
    }
    if value.is_null() {
        return t("vibe.import_unset").into();
    }
    let mut label = profile(value);
    if text(&value["effort"]).is_empty() {
        label.push_str(&format!(" · {}", t("vibe.default")));
    }
    if let Some(prompt) = value["prompt"].as_str() {
        label.push_str(&format!("\n{} · {prompt}", t("vibe.role_prompt")));
    }
    label
}

fn comparison(p: theme::Palette, i: usize, item: &VibeImportItem, spoken: &mut String) -> Div {
    let label = match item.kind.as_str() {
        "main" => t("vibe.main").to_owned(),
        "level" => t("vibe.collaboration").to_owned(),
        "fallback" => format!("{}  {}", t("vibe.fallback"), item.name),
        _ => format!("{}  ·  {}", t("vibe.role"), item.name),
    };
    let (status, color) = match item.state.as_str() {
        "added" => (t("vibe.import_added"), p.accent),
        "changed" => (t("vibe.import_changed"), p.accent),
        "removed" => (t("vibe.import_removed"), p.danger),
        _ => (t("vibe.import_kept"), p.muted),
    };
    spoken.push_str(&format!("  {label}  {status}"));
    let mut values = row().items_start().flex_wrap().gap_2();
    for (side, value) in [
        ("vibe.import_current", &item.current),
        ("vibe.import_next", &item.next),
    ] {
        let caption = t(side);
        let label = value_label(value);
        spoken.push_str(&format!("  {caption}  {label}"));
        values = values.child(
            column()
                .flex_1()
                .min_w(px(196.))
                .max_w_full()
                .debug_selector(move || format!("v-import-{i}-{side}"))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(p.muted))
                        .child(caption),
                )
                .child(div().child(label)),
        );
    }
    spoken.push_str(&format!("  {}", item.error));
    group(p)
        .p_3()
        .gap_1()
        .debug_selector(move || format!("v-import-item-{i}"))
        .child(
            row()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(label),
                )
                .child(div().flex_shrink_0().text_color(rgb(color)).child(status)),
        )
        .child(values)
        .when(!item.error.is_empty(), |d| {
            d.child(div().text_color(rgb(p.danger)).child(item.error.clone()))
        })
}
