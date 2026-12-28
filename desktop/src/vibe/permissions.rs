//! How far agents may go on their own. One device-wide choice, asked once
//! before the first Vibe workspace and attached to every new run.
use super::*;

impl Desktop {
    /// Until the first setup is answered, requests keep the stricter mode.
    pub(super) fn yolo(&self) -> bool {
        self.local.preferences.vibe_yolo == Some(true)
    }

    pub(super) fn set_yolo(&mut self, on: bool) {
        self.local.preferences.vibe_yolo = Some(on);
        self.save();
    }

    /// The host freezes this choice for the whole run, so only new runs carry it.
    pub(super) fn with_permissions(&self, mut q: Value) -> Value {
        if matches!(text(&q["op"]), "send" | "restart") {
            q["yolo"] = self.yolo().into();
        }
        q
    }

    pub(super) fn yolo_option(
        &self,
        id: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Div {
        let p = self.palette;
        group(p)
            .child(
                self.vcheckbox(id, t("vibe.yolo"), on, cx, action)
                    .w_full()
                    .child(div().flex_shrink_0().whitespace_nowrap().child(on_off(on))),
            )
            .child(
                column()
                    .px(px(6.))
                    .gap_1()
                    .text_color(rgb(p.muted))
                    .child(t("vibe.yolo_hint"))
                    .child(t("vibe.yolo_scope")),
            )
    }

    pub(super) fn yolo_chip(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let on = self.yolo();
        self.vbtn(
            "v-yolo",
            format!("{} {}", t("vibe.yolo_short"), on_off(on)),
            cx,
            |s, _, _| s.set_yolo(!s.yolo()),
        )
        .native_tooltip(format!("{} {}", t("vibe.yolo_hint"), t("vibe.yolo_scope")))
        .when(on, |d| d.bg(rgb(p.selection)).text_color(rgb(p.accent)))
    }

    /// Only for the next request of this chat. It turns itself off once that has been accepted.
    pub(super) fn plan_chip(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let on = self.vibe.plans.contains(&self.vibe.key());
        self.vbtn(
            "v-plan",
            format!("{} {}", t("vibe.plan_mode"), on_off(on)),
            cx,
            |s, _, _| {
                let key = s.vibe.key();
                if !s.vibe.plans.remove(&key) {
                    s.vibe.plans.insert(key);
                }
            },
        )
        .native_tooltip(t("vibe.plan_mode_hint"))
        .when(on, |d| d.bg(rgb(p.selection)).text_color(rgb(p.accent)))
    }

    pub(crate) fn vibe_permission_settings(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        self.settings_group(
            "vibe",
            Some(t("vibe.title").into()),
            None,
            vec![
                self.settings_toggle(
                    "vibe-yolo",
                    t("vibe.yolo"),
                    Some(format!("{} {}", t("vibe.yolo_hint"), t("vibe.yolo_scope")).into()),
                    self.yolo(),
                    true,
                    cx,
                    |s, _, _| s.set_yolo(!s.yolo()),
                )
                .into_any_element(),
            ],
        )
    }

    /// Nothing is saved until Start. Escape and the toolbar return to manual mode.
    pub(super) fn vibe_intro(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        self.vibe.navigation.begin_frame();
        let p = self.palette;
        let on = !self.vibe.intro_off;
        let card = column()
            .debug_selector(|| "v-intro".into())
            .w_full()
            .max_w(px(480.))
            .gap_3()
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("vibe.intro_title")),
            )
            .child(div().text_color(rgb(p.muted)).child(t("vibe.intro_hint")))
            .child(self.yolo_option("v-intro-yolo", on, cx, |s, _, _| {
                s.vibe.intro_off = !s.vibe.intro_off
            }))
            .child(
                row().justify_end().child(
                    self.vbtn("v-intro-start", t("vibe.intro_start"), cx, |s, w, cx| {
                        s.set_yolo(!s.vibe.intro_off);
                        w.focus(&s.focus);
                        cx.notify();
                    })
                    .h(px(30.))
                    .min_w(px(80.))
                    .bg(rgb(p.accent_fill))
                    .text_color(rgb(p.on_accent))
                    .font_weight(FontWeight::SEMIBOLD),
                ),
            );
        let bar = toolbar(p)
            .px_2()
            .child(self.vicon(
                "vibe-toggle",
                UiIcon::Terminal,
                t("vibe.manual"),
                cx,
                |s, w, cx| s.set_vibe(false, w, cx),
            ))
            .child(title(t("vibe.title")));
        div()
            .id("desktop")
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .track_focus(&self.focus)
            .tab_group()
            .font_family(platform::UI_FONT)
            .text_size(px(13.))
            .bg(rgb(p.bg))
            .text_color(rgb(p.fg))
            .capture_any_mouse_down(|_, _, _| crate::cadence::wake())
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                match e.keystroke.key.as_str() {
                    "escape" if s.dialog.is_some() => s.dismiss_dialog(cx),
                    _ if s.dialog.is_some() => return,
                    "tab" => {
                        if e.keystroke.modifiers.shift {
                            w.focus_prev()
                        } else {
                            w.focus_next()
                        }
                        s.vibe.navigation.reveal(w.focused(cx));
                    }
                    "escape" if !e.is_held => s.set_vibe(false, w, cx),
                    _ => return,
                }
                w.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
            .child(bar)
            .child(
                self.vibe
                    .list("v-intro-page")
                    .items_center()
                    .p_4()
                    .child(card),
            )
    }
}
