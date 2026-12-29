//! Tokens and remaining quota of every agent on a host, always side by side.
use super::activity::section;
use super::*;
use dgl_core::agent::{format_duration_s, format_tokens, now_ms};

/// Narrower cards put a token count below its label.
const TOKEN_LINE: f32 = 296.;

pub(super) fn percent(value: f64) -> String {
    // Never round the last bit of an allowance to nothing.
    format!("{:.0}", if value > 0. { value.max(1.) } else { 0. })
}

fn window_order(limit: &VibeLimit) -> u8 {
    match limit.window.as_str() {
        "five_hour" => 0,
        "seven_day" => 1,
        _ => 2,
    }
}

// Providers can return the weekly window first or interleave model families.
// Keep the families in their original order, with unscoped limits before any heading.
fn card_limits(usage: &VibeUsage) -> Vec<&VibeLimit> {
    let mut scopes = HashMap::from([("", 0)]);
    for (index, limit) in usage.limits.iter().enumerate() {
        scopes.entry(&limit.scope).or_insert(index + 1);
    }
    let mut limits: Vec<_> = usage.limits.iter().collect();
    limits.sort_by_key(|l| (scopes[l.scope.as_str()], window_order(l)));
    limits
}

fn strip_limits(usage: &VibeUsage) -> Vec<&VibeLimit> {
    let mut limits = usage.tightest();
    limits.sort_by_key(|l| window_order(l));
    limits
}

fn with_clock(text: String, seconds: u64, now_ms: u64) -> String {
    let zone = jiff::tz::TimeZone::system();
    let local = |s: u64| {
        let instant = jiff::Timestamp::from_second(i64::try_from(s).ok()?).ok()?;
        Some(zone.to_datetime(instant))
    };
    let Some(time) = local(seconds) else {
        return text;
    };
    let format = if local(now_ms / 1000).is_some_and(|now| now.date() == time.date()) {
        "%H:%M"
    } else {
        "%m/%d %H:%M"
    };
    format!("{text} · {}", time.strftime(format))
}

fn reset(limit: &VibeLimit, now: u64) -> Option<String> {
    let limit = limit.limit();
    let left = limit.resets_in_s(now)?;
    Some(with_clock(
        tr!("agent_status.limit.resets_in", format_duration_s(left)),
        limit.resets_at?,
        now,
    ))
}

fn tokens(usage: &VibeTokens) -> String {
    tr!(
        "vibe.usage_cached",
        format_tokens(usage.input),
        format_tokens(usage.cached),
        format_tokens(usage.output)
    )
}

pub(super) fn retry(usage: &VibeUsage, now: u64) -> Option<String> {
    let text = with_clock(
        tr!(
            "vibe.usage_blocked",
            format_duration_s(usage.blocked_for(now)?)
        ),
        usage.blocked as u64,
        now,
    );
    Some(if usage.blocked_models.is_empty() {
        text
    } else {
        format!("{}  {text}", usage.blocked_models.join(", "))
    })
}

impl Desktop {
    fn usage_icon(&self, name: &str) -> Div {
        div().flex_shrink_0().children(self.logo(name, 14.))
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
        let now = now_ms();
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
            let blocked = usage.blocked_for(now);
            if let Some(wait) = blocked {
                let wait = with_clock(
                    format!("× {}", format_duration_s(wait)),
                    usage.blocked as u64,
                    now,
                );
                words.extend(retry(usage, now));
                item = item.child(div().text_color(rgb(p.danger)).child(wait));
            }
            let mut limits = strip_limits(usage);
            for limit in &limits {
                let name = limit.limit().title();
                words.push(format!(
                    "{name} {}",
                    tr!("vibe.usage_left", percent(limit.remaining()))
                ));
                words.extend(reset(limit, now));
            }
            if width < 1020. {
                // Keep the one that ends the work first.
                limits.sort_by(|a, b| a.remaining().total_cmp(&b.remaining()));
                limits.truncate(1);
            }
            for limit in &limits {
                let name = limit.limit().title();
                let left = percent(limit.remaining());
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
            .native_tooltip(spoken.join("\n"))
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
            .gap(px(6.))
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
        if let Some(text) = retry(usage, now) {
            card = card.child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(rgb(p.danger))
                    .child(text),
            );
        }
        if usage.limits.is_empty() && !checking {
            card = card.child(line().child(muted(t("vibe.usage_none").into())));
        }
        let mut scope = "";
        for limit in card_limits(usage) {
            // AGY has one pair of windows for every model family.
            if limit.scope != scope {
                scope = &limit.scope;
                card = card.child(line().child(muted(scope.into())));
            }
            let left = limit.remaining();
            let mut label = line()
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
                );
            let mut reset = reset(limit, now).map(muted);
            // Leave room for the month and day on resets outside today.
            if width >= 360. {
                label = label.children(reset.take());
            }
            card = card
                .child(label)
                .children(reset.map(|text| line().child(text)))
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
        const GAP: f32 = 12.;
        let inner = (width - GUTTER * 2.).max(120.);
        let columns = ((inner + GAP) / (TOKEN_LINE + GAP)).floor().max(1.);
        let columns = columns.min(state.usage.len().max(1) as f32);
        let card = ((inner + GAP) / columns - GAP).floor().min(440.);
        let mut cards = column().flex_none().gap(px(GAP)).px(px(GUTTER)).py(px(GAP));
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

#[cfg(test)]
mod tests {
    use super::{VibeLimit, VibeUsage, card_limits, reset, strip_limits, with_clock};

    #[test]
    fn every_scope_and_the_strip_show_five_hours_before_seven_days() {
        let limit = |scope: &str, window: &str, used| VibeLimit {
            scope: scope.into(),
            window: window.into(),
            used,
            ..Default::default()
        };
        let usage = VibeUsage {
            limits: vec![
                limit("Gemini", "seven_day", 60.),
                limit("Claude", "seven_day", 30.),
                limit("", "credits", 4.),
                limit("Claude", "five_hour", 10.),
                limit("Gemini", "five_hour", 5.),
            ],
            ..Default::default()
        };
        let shown = |limits: Vec<&VibeLimit>| limits.iter().map(|l| l.used).collect::<Vec<_>>();
        assert_eq!(shown(card_limits(&usage)), [4., 5., 60., 10., 30.]);
        assert_eq!(shown(strip_limits(&usage)), [10., 60., 4.]);
    }

    #[test]
    fn reset_pairs_the_countdown_with_the_local_clock_only_when_known() {
        let now = 1_800_000_000_000;
        let time = jiff::Timestamp::from_second(1_800_000_000 + 3 * 86400 + 22 * 60).unwrap();
        let mut limit = VibeLimit::default();
        assert_eq!(reset(&limit, now), None);
        limit.resets_at = Some(time.as_second() as f64);
        let label = reset(&limit, now).unwrap();
        assert!(label.contains("3d"), "{label}");
        assert!(label.ends_with(&crate::i18n::local_time(time, "%m/%d %H:%M")));
        assert_eq!(with_clock("wait".into(), u64::MAX, now), "wait");
    }

    #[test]
    fn reset_drops_the_date_at_local_midnight() {
        let time = jiff::civil::date(2027, 1, 1)
            .at(0, 5, 0, 0)
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .unwrap()
            .timestamp();
        let limit = VibeLimit {
            resets_at: Some(time.as_second() as f64),
            ..Default::default()
        };
        let midnight = time.as_millisecond() as u64 - 5 * 60_000;
        assert!(
            reset(&limit, midnight - 1)
                .unwrap()
                .ends_with(" · 01/01 00:05")
        );
        assert!(reset(&limit, midnight).unwrap().ends_with(" · 00:05"));
    }
}
