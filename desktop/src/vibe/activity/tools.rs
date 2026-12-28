//! The chat folds older tools without removing events from the transcript or execution log.
use super::*;

const RECENT: usize = 5;

#[derive(PartialEq)]
pub(super) struct ToolRun {
    pub(super) anchor: u64,
    start: usize,
    count: usize,
    open: bool,
}

/// Keep each visible tool a real virtual-list row so its output can be opened,
/// copied and re-anchored by event number just like an ordinary message.
pub(super) fn append_messages(
    rows: &mut Vec<ChatRow>,
    messages: &[VibeMessage],
    query: &str,
    chat: Option<&ChatList>,
) {
    let mut start = 0;
    for group in messages.chunk_by(|a, b| a.role == "tool" && b.role == "tool") {
        let mut skip = 0;
        if query.is_empty() && group.len() > RECENT {
            // Paging may prepend tools to an already expanded group. Its original
            // anchor is still in the run, even though it is no longer first.
            let anchor = chat.filter(|c| !c.unfolded.is_empty()).and_then(|c| {
                group
                    .iter()
                    .find(|m| c.unfolded.contains(&m.seq))
                    .map(|m| m.seq)
            });
            rows.push(ChatRow::Tools(ToolRun {
                anchor: anchor.unwrap_or(group[0].seq),
                start,
                count: group.len(),
                open: anchor.is_some(),
            }));
            if anchor.is_none() {
                skip = group.len() - RECENT;
            }
        }
        for (offset, m) in group.iter().enumerate() {
            // Don't take an open output away from a reader as more tools arrive.
            if offset < skip && !chat.is_some_and(|c| c.expanded.contains(&m.seq)) {
                continue;
            }
            if query.is_empty() || m.body.to_lowercase().contains(query) {
                rows.push(ChatRow::Message {
                    seq: m.seq,
                    index: start + offset,
                });
            }
        }
        start += group.len();
    }
}

// Older requests may have no task details. Never use the current chat settings
// for a past event, especially after a fallback changed the executing model.
fn tool_author(m: &VibeMessage, tasks: &[VibeTask]) -> String {
    let author = m.author();
    if m.task.is_empty() || m.model.is_empty() || m.agent.is_empty() {
        return author;
    }
    let Some(task) = tasks.iter().find(|task| task.id == m.task) else {
        return author;
    };
    let mut matches = [&task.profile, &task.origin]
        .into_iter()
        .filter(|profile| profile["agent"] == m.agent && profile["model"] == m.model)
        .map(|profile| text(&profile["effort"]).trim());
    if let Some(effort) = matches.next().filter(|s| !s.is_empty())
        && matches.all(|other| effort == other)
    {
        return format!("{author} · {effort}");
    }
    author
}

impl Desktop {
    pub(super) fn tool_group(
        &self,
        item: Div,
        key: &str,
        run: &ToolRun,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let target = key.to_owned();
        let (anchor, open) = (run.anchor, run.open);
        let label = tr!("vibe.tools_used", run.count);
        let action = t(if open {
            "common.collapse"
        } else {
            "common.expand"
        });
        let state = self.vibe.state();
        let older = &state.messages[run.start..run.start + run.count - RECENT];
        let mut summary = vec![label.clone(), action.into()];
        let mut marks = row().gap_1();
        // Don't bury an unfinished or failed command in a closed group.
        if !open {
            for status in ["failed", "declined", "waiting", "running"] {
                let count = older
                    .iter()
                    .filter(|m| m.tool_state(state.connected) == status)
                    .count();
                if count > 0 {
                    let (icon, name, color) = status_style(p, status);
                    summary.push(format!("{name} {count}"));
                    marks = marks.child(
                        div()
                            .text_color(rgb(color))
                            .child(format!("{icon} {count}")),
                    );
                }
            }
        }
        let spoken = summary.join(" · ");
        item.py(px(1.)).child(
            self.vbutton(
                format!("v-tools-{anchor}").into(),
                spoken.clone().into(),
                cx,
                move |s, _, _| {
                    let Some(chat) = s.vibe.chats.get_mut(&target) else {
                        return;
                    };
                    let Some(index) = chat.rows.iter().position(
                        |row| matches!(row, ChatRow::Tools(group) if group.anchor == anchor),
                    ) else {
                        return;
                    };
                    if chat.unfolded.remove(&anchor) {
                        // Explicitly folding the group also closes older tool outputs.
                        if let ChatRow::Tools(group) = &chat.rows[index] {
                            for row in chat.rows.iter().skip(index + 1).take(group.count - RECENT) {
                                if let ChatRow::Message { seq, .. } = row {
                                    chat.expanded.remove(seq);
                                }
                            }
                        }
                    } else {
                        chat.unfolded.insert(anchor);
                        // An end-following list would otherwise jump past the rows just revealed.
                        if chat.scroll.logical_scroll_top().item_ix >= chat.rows.len() {
                            chat.scroll.scroll_to(ListOffset {
                                item_ix: index,
                                offset_in_item: px(0.),
                            });
                        }
                    }
                },
            )
            .native_tooltip(spoken)
            .w_full()
            .h(px(26.))
            .gap_2()
            .text_size(px(12.))
            .text_color(rgb(p.muted))
            .child(
                if open {
                    UiIcon::ChevronDown
                } else {
                    UiIcon::ChevronRight
                }
                .render(p.muted)
                .size(px(12.)),
            )
            .child(div().truncate().min_w_0().child(label))
            .child(marks)
            .child(div().flex_1().h(px(1.)).bg(rgb(p.line))),
        )
    }

    pub(super) fn tool_row(
        &self,
        item: Div,
        key: &str,
        m: &VibeMessage,
        opened: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let seq = m.seq;
        let state = self.vibe.state();
        let p = self.palette;
        let summary: String = m
            .body
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(180)
            .collect();
        let target = key.to_owned();
        let author = tool_author(m, &state.tasks);
        let status = m.tool_state(state.connected);
        let (mark, label, color) = status_style(p, status);
        // Finished tools stay in the background. Only their mark tells them apart.
        let done = status == "done";
        let spoken = [t("vibe.tools"), &summary, &author, label]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("  ");
        let mut tool = item.py(px(1.)).child(
            self.vbutton(
                format!("v-tool-{seq}").into(),
                spoken.clone().into(),
                cx,
                move |s, _, _| s.vibe.toggle_row(&target, seq),
            )
            .native_tooltip(spoken)
            .w_full()
            .h(px(24.))
            .gap_2()
            .child(
                if opened {
                    UiIcon::ChevronDown
                } else {
                    UiIcon::ChevronRight
                }
                .render(p.muted)
                .size(px(12.)),
            )
            .child(
                div()
                    .debug_selector(move || format!("v-tool-{seq}-mark"))
                    .flex_shrink_0()
                    .w(px(12.))
                    .text_color(rgb(if done { p.muted } else { color }))
                    .when(!status.is_empty(), |d| d.child(mark)),
            )
            .child(div().flex_1().min_w_0().truncate().child(summary))
            .when(!done && !status.is_empty(), |d| {
                d.child(
                    div()
                        .debug_selector(move || format!("v-tool-{seq}-status"))
                        .flex_shrink_0()
                        .font_family(platform::UI_FONT)
                        .text_color(rgb(color))
                        .child(label),
                )
            })
            .when(!author.is_empty(), |d| {
                d.child(
                    row()
                        .debug_selector(move || format!("v-tool-{seq}-author"))
                        .max_w(relative(0.4))
                        .font_family(platform::UI_FONT)
                        .children(self.logo(&m.agent, 12.))
                        .child(div().min_w_0().truncate().child(author)),
                )
            })
            .text_size(px(12.))
            .font_family(platform::TERMINAL_FONT)
            .text_color(rgb(p.muted)),
        );
        if opened {
            tool = tool.child(self.output_block(
                &format!("v-tool-{seq}"),
                t("vibe.tools"),
                &m.body,
                true,
                cx,
            ));
        }
        tool
    }
}

#[cfg(test)]
mod tests {
    use super::{ChatList, ChatRow, VibeMessage, VibeTask, append_messages, tool_author};
    use serde_json::json;

    #[test]
    fn effort_belongs_to_the_matching_task_and_agent_that_ran_the_tool() {
        let mut task = VibeTask {
            id: "a".into(),
            profile: json!({"agent":"Codex","model":"x","effort":"high"}),
            origin: json!({"agent":"Claude","model":"y","effort":"low"}),
            ..Default::default()
        };
        let mut message = VibeMessage {
            task: "a".into(),
            agent: "Codex".into(),
            model: "x".into(),
            ..Default::default()
        };
        let author = |m: &VibeMessage, task: &VibeTask| tool_author(m, std::slice::from_ref(task));
        assert_eq!(author(&message, &task), "Codex · x · high");
        message.agent = "Claude".into();
        assert_eq!(author(&message, &task), "Claude · x");
        message.model = "y".into();
        assert_eq!(author(&message, &task), "Claude · y · low");
        task.profile = json!({"agent":"Claude","model":"y","effort":"high"});
        assert_eq!(author(&message, &task), "Claude · y");
        task.profile = serde_json::Value::Null;
        task.id = "another".into();
        assert_eq!(author(&message, &task), "Claude · y");
    }

    #[test]
    fn only_consecutive_tools_fold_and_search_exposes_the_original_rows() {
        let messages: Vec<_> = (1..=22)
            .map(|seq| VibeMessage {
                seq,
                body: format!("Step {seq}."),
                role: match seq {
                    1 => "user",
                    8 => "delegate",
                    14 => "report",
                    22 => "assistant",
                    _ => "tool",
                }
                .into(),
                ..Default::default()
            })
            .collect();
        let visible = |q: &str, chat: &ChatList| {
            let mut rows = vec![];
            append_messages(&mut rows, &messages, q, Some(chat));
            rows.iter()
                .map(|r| match r {
                    ChatRow::Tools(run) => -(run.count as i64),
                    ChatRow::Message { seq, index } => {
                        assert_eq!(*seq, messages[*index].seq);
                        *seq as i64
                    }
                    _ => unreachable!(),
                })
                .collect::<Vec<_>>()
        };
        let mut chat = ChatList::default();
        assert_eq!(
            visible("", &chat),
            [
                1, -6, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, -7, 17, 18, 19, 20, 21, 22
            ]
        );
        assert_eq!(visible("step 2.", &chat), [2]);
        assert_eq!(visible("step", &chat), (1..=22).collect::<Vec<_>>());
        chat.unfolded.insert(2);
        chat.expanded.insert(15);
        assert_eq!(
            visible("", &chat),
            [
                1, -6, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, -7, 15, 17, 18, 19, 20, 21, 22
            ]
        );
    }
}
