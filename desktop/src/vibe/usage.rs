//! Tokens and remaining quota of every agent on a host, always side by side.
use super::activity::section;
use super::*;
use dgl_core::agent::{Agent, format_duration_s, format_tokens, now_ms};

/// Narrower cards put a token count below its label.
const TOKEN_LINE: f32 = 296.;

pub(super) fn percent(value: f64) -> String {
    // Never round the last bit of an allowance to nothing.
    format!("{:.0}", if value > 0. { value.max(1.) } else { 0. })
}

fn tokens(usage: &VibeTokens) -> String {
    tr!(
        "vibe.usage_cached",
        format_tokens(usage.input),
        format_tokens(usage.cached),
        format_tokens(usage.output)
    )
}

pub(super) fn retry(usage: &VibeUsage) -> Option<String> {
    let text = tr!(
        "vibe.usage_blocked",
        format_duration_s(usage.blocked_for(now_ms())?)
    );
    Some(if usage.blocked_models.is_empty() {
        text
    } else {
        format!("{}  {text}", usage.blocked_models.join(", "))
    })
}

impl Desktop {
    fn usage_icon(&self, name: &str) -> Div {
        div().flex_shrink_0().children(
            Agent::ALL
                .iter()
                .find(|a| a.key().eq_ignore_ascii_case(name))
                .map(|a| self.agent_icon(*a, 14.)),
        )
    }

    fn remaining_color(&self, limit: &VibeLimit) -> u32 {
        if limit.remaining() <= 10. {
            self.palette.caution
        } else {
            self.palette.fg
        }
    }

    /// One line for the status bar. It names every agent, whichever one is running.
    pub(super) fn usage_strip(&self, width: f32, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let p = self.palette;
        let state = self.vibe.state();
        let mut spoken = vec![t("vibe.usage").to_owned()];
        // The HUD counts what is used. Say that this counts down.
        let mut line = row().gap_3().min_w_0().overflow_hidden().child(
            div()
                .flex_none()
                .text_color(rgb(p.muted))
                .child(t("vibe.usage_remaining")),
        );
        for usage in &state.usage {
            let mut item = row()
                .gap_1()
                .flex_shrink_0()
                .child(self.usage_icon(&usage.agent));
            let mut words = vec![usage.label().to_owned()];
            let blocked = usage.blocked_for(now_ms());
            if let Some(wait) = blocked {
                let wait = format!("× {}", format_duration_s(wait));
                words.extend(retry(usage));
                item = item.child(div().text_color(rgb(p.danger)).child(wait));
            }
            let mut limits = usage.tightest();
            if width < 1020. {
                // Keep the one that ends the work first.
                limits.sort_by(|a, b| a.remaining().total_cmp(&b.remaining()));
                limits.truncate(1);
            }
            for limit in &limits {
                let name = limit.limit().title();
                let left = percent(limit.remaining());
                words.push(format!("{name} {}", tr!("vibe.usage_left", left)));
                item = item
                    .child(div().text_color(rgb(p.muted)).child(name))
                    .child(
                        div()
                            .text_color(rgb(self.remaining_color(limit)))
                            .child(format!("{left}%")),
                    );
            }
            if limits.is_empty() && blocked.is_none() {
                item = item.child(div().text_color(rgb(p.muted)).child("–"));
            }
            line = line.child(item);
            spoken.push(words.join(" "));
        }
        (!state.usage.is_empty()).then(|| {
            self.vbutton(
                "v-usage-strip".into(),
                spoken.join(" · ").into(),
                cx,
                move |s, _, _| s.vibe.inspect(Inspector::Usage, width),
            )
            .h(px(22.))
            .min_w_0()
            .flex_initial()
            .text_size(px(12.))
            .child(line)
        })
    }

    // Known widths and line heights. Wrapping rows of measured text inside a
    // scrolling page made every frame of Home many times as slow.
    fn usage_card(&self, usage: &VibeUsage, checking: bool, chat: bool, width: f32) -> Div {
        let p = self.palette;
        let line = || row().h(px(20.)).flex_none().gap_2();
        let muted = |text: String| {
            div()
                .flex_none()
                .text_size(px(12.))
                .text_color(rgb(p.muted))
                .child(text)
        };
        let now = now_ms();
        let checked = (now / 1000).saturating_sub(usage.sampled as u64);
        let mut card = group(p)
            .debug_selector({
                let name = usage.agent.clone();
                move || format!("v-usage-{name}")
            })
            .w(px(width))
            .flex_none()
            .gap_1()
            .child(
                line()
                    .child(self.usage_icon(&usage.agent))
                    .child(title(usage.label().to_owned()))
                    .child(muted(if checking {
                        t("vibe.usage_checking").into()
                    } else if usage.sampled > 0. && checked >= 60 {
                        tr!("vibe.usage_checked", format_duration_s(checked))
                    } else {
                        String::new()
                    })),
            );
        if let Some(text) = retry(usage) {
            card = card.child(line().text_color(rgb(p.danger)).child(title(text)));
        }
        if usage.limits.is_empty() && !checking {
            card = card.child(line().child(muted(t("vibe.usage_none").into())));
        }
        let mut scope = "";
        for limit in &usage.limits {
            // AGY has one pair of windows for every model family.
            if limit.scope != scope {
                scope = &limit.scope;
                card = card.child(line().child(muted(scope.into())));
            }
            let left = limit.remaining();
            card = card
                .child(
                    line()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(limit.limit().title()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_color(rgb(self.remaining_color(limit)))
                                .child(tr!("vibe.usage_left", percent(left))),
                        )
                        .when_some(limit.limit().resets_in_s(now), |d, secs| {
                            d.child(muted(tr!(
                                "agent_status.limit.resets_in",
                                format_duration_s(secs)
                            )))
                        }),
                )
                .child(
                    self.gauge(left / 100., self.limit_color(limit.used))
                        .flex_none(),
                );
        }
        for (label, spent) in [
            ("vibe.usage_chat", usage.chat.as_ref().filter(|_| chat)),
            ("vibe.usage_hours", usage.hours.as_ref()),
            ("vibe.usage_week", usage.week.as_ref()),
        ] {
            let Some(spent) = spent else { continue };
            let label = div().text_size(px(12.)).child(t(label));
            let value = muted(tokens(spent));
            card = if width < TOKEN_LINE {
                card.child(line().child(label)).child(line().child(value))
            } else {
                card.child(line().justify_between().child(label).child(value))
            };
        }
        card
    }

    fn usage_cards(&self, state: &VibeHostOverview, width: f32, chat: bool) -> Div {
        const GAP: f32 = 8.;
        let inner = (width - GAP * 2.).max(120.);
        let columns = ((inner + GAP) / (TOKEN_LINE + GAP)).floor().max(1.);
        let columns = columns.min(state.usage.len().max(1) as f32);
        let card = ((inner + GAP) / columns - GAP).floor().min(440.);
        let mut cards = column().flex_none().gap(px(GAP)).p(px(GAP));
        for group in state.usage.chunks(columns as usize) {
            let mut line = div().flex().items_start().flex_none().gap(px(GAP));
            for usage in group {
                let checking = state.checking_usage.contains(&usage.agent);
                line = line.child(self.usage_card(usage, checking, chat, card));
            }
            cards = cards.child(line);
        }
        if state.usage.is_empty() {
            cards = cards.child(t("vibe.usage_empty"));
        }
        cards
    }

    pub(super) fn usage_view(&self, width: f32) -> Stateful<Div> {
        let state = self.vibe.state();
        self.vibe
            .list("v-usage")
            .child(self.usage_cards(state, width, !state.conversation.is_empty()))
            .child(
                div()
                    .px(px(GUTTER))
                    .pb_2()
                    .text_size(px(12.))
                    .text_color(rgb(self.palette.muted))
                    .child(t("vibe.usage_note")),
            )
    }

    pub(super) fn usage_refresh(&self, host: &str, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = host.to_owned();
        self.vicon(
            format!("v-usage-refresh-{host}"),
            UiIcon::Refresh,
            t("vibe.refresh"),
            cx,
            move |s, _, cx| s.refresh_usage(&id, cx),
        )
    }

    /// Every host has its own accounts, so Home shows them apart.
    pub(super) fn home_usage(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let mut out = column().flex_shrink_0();
        for (host, state) in &self.vibe.hosts {
            if state.connected && !state.usage.is_empty() {
                let name = format!("{}    {}", t("vibe.usage"), self.host_label(host));
                out = out
                    .child(section(self.palette, &name).child(self.usage_refresh(host, cx)))
                    .child(self.usage_cards(state, width, false));
            }
        }
        out
    }

    /// A reading is no action. It keeps Send, the draft and the selection as they are.
    fn refresh_usage(&mut self, host: &str, cx: &mut Context<Self>) {
        let Some(state) = self.vibe.hosts.get(host).filter(|s| s.connected && !s.busy) else {
            return;
        };
        let request = json!({"op":"usage"});
        #[cfg(debug_assertions)]
        if self.vibe.sample {
            self.vibe.sample_request = request;
            return;
        }
        if let Some(conn) = self.vibe.connections.get(host)
            && conn.vibe_request(state.version, request).is_ok()
        {
            self.vibe.tick = 0;
            cx.notify();
        }
    }
}
