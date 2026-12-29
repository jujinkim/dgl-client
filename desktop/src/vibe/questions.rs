//! One ticket at a time. The provider owns the meaning of each option;
//! these controls send only its index and the displayed approval revision.
use super::*;

impl Desktop {
    pub(super) fn question_form(
        &self,
        ticket: &VibeApproval,
        form: &QuestionForm,
        prefix: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let state = self.vibe.state();
        let id = &ticket.id;
        let key = (self.vibe.here.host.clone(), id.clone(), ticket.revision);
        let selected = self
            .vibe
            .choices
            .get(&key)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let multiple = form.multiple;
        let mut meta = Vec::new();
        if form.total > 1 {
            meta.push(format!("{} / {}", form.index, form.total));
        }
        if !form.header.is_empty() {
            meta.push(form.header.clone());
        }
        if !form.options.is_empty() {
            meta.push(
                t(if multiple {
                    "vibe.question_many"
                } else {
                    "vibe.question_one"
                })
                .into(),
            );
        }
        let mut body = column()
            .gap_2()
            .when(!meta.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(p.muted))
                        .child(meta.join(" · ")),
                )
            })
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(form.question.clone()),
            );
        if !state.connected || !form.valid() {
            return column().child(ticket.body.clone());
        }
        for (index, choice) in form.options.iter().enumerate() {
            let picked = selected.contains(&index);
            let icon = match (multiple, picked) {
                (false, true) => UiIcon::RadioSelected,
                (false, false) => UiIcon::Radio,
                (true, true) => UiIcon::CheckboxChecked,
                (true, false) => UiIcon::Checkbox,
            };
            let label = if choice.recommended {
                format!("{} · {}", choice.label, t("vibe.recommended"))
            } else {
                choice.label.clone()
            };
            let spoken = format!(
                "{}  {label}  {}  {}",
                form.question,
                choice.description,
                on_off(picked)
            );
            let key = key.clone();
            body = body.child(
                self.vbutton(
                    format!("{prefix}-choice-{id}-{index}").into(),
                    spoken.into(),
                    cx,
                    move |s, _, cx| {
                        let state = s.vibe.state();
                        if s.vibe.here.host != key.0
                            || !state.connected
                            || state.busy
                            || !state.approvals.iter().any(|a| {
                                a.kind == "question" && a.id == key.1 && a.revision == key.2
                            })
                        {
                            return;
                        }
                        let indices = s.vibe.choices.entry(key.clone()).or_default();
                        if !multiple {
                            *indices = vec![index];
                        } else if indices.contains(&index) {
                            indices.retain(|n| *n != index);
                        } else {
                            indices.push(index);
                            indices.sort_unstable();
                        }
                        cx.notify();
                    },
                )
                .h_auto()
                .w_full()
                .p_2()
                .gap_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(if picked { p.accent } else { p.line }))
                .when(picked, |d| d.bg(rgb(p.selection)))
                .child(icon.render(if picked { p.accent } else { p.muted }))
                .child(
                    column()
                        .flex_1()
                        .gap_1()
                        .child(div().font_weight(FontWeight::MEDIUM).child(label))
                        .when(!choice.description.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(p.muted))
                                    .child(choice.description.clone()),
                            )
                        }),
                ),
            );
        }

        let mut q = json!({"op":"decide","approval":id,"revision":ticket.revision,"answer":false});
        let mut actions = row().flex_wrap().gap_2().child(self.cmd(
            format!("{prefix}-deny-{id}"),
            t("vibe.decline"),
            q.clone(),
            cx,
        ));
        if form.custom {
            let (action, label) = if form.options.is_empty() {
                ("answer", "vibe.answer")
            } else {
                ("custom", "vibe.question_custom")
            };
            q["answer"] = true.into();
            actions = actions.child(self.ask(
                format!("{prefix}-{action}-{id}"),
                t(label),
                t("vibe.answer"),
                q.clone(),
                cx,
            ));
        }
        if !form.options.is_empty() {
            let label = t(if form.index < form.total {
                "vibe.question_next"
            } else {
                "vibe.answer"
            });
            if selected.is_empty() || state.busy {
                actions = actions.child(div().px(px(9.)).text_color(rgb(p.muted)).child(label));
            } else {
                q["answer"] = json!({"selected":selected});
                actions = actions.child(
                    self.cmd(format!("{prefix}-answer-{id}"), label, q, cx)
                        .bg(rgb(p.selection))
                        .border_color(rgb(p.accent))
                        .text_color(rgb(p.accent))
                        .font_weight(FontWeight::SEMIBOLD),
                );
            }
        }
        body.child(actions)
    }
}
