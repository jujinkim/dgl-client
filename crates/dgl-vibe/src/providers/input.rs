//! Normalize only structured tool requests. Never look for questions in prose.
use super::*;

pub(super) enum Format {
    Codex,
    Claude,
    Grok,
}

/// Validate the whole batch before opening its first ticket. Each ticket has
/// its own revision so another device can take over at the current question.
pub(super) fn forms(request: &Value, format: Format) -> Result<Vec<QuestionForm>> {
    let items = request["questions"].list();
    require(
        safe_question(request) && (1..=16).contains(&items.len()),
        "protocol",
    )?;
    let mut keys = HashSet::new();
    items
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let codex = matches!(format, Format::Codex);
            let key = q.s(if codex { "id" } else { "question" });
            require(
                nonempty(key)
                    && keys.insert(key)
                    && safe_question(q)
                    && (q["options"].is_null() || q["options"].is_array())
                    && q["options"].list().len() <= 64,
                "protocol",
            )?;
            let options: Vec<_> = q["options"]
                .list()
                .iter()
                .map(|o| Choice {
                    label: o.s("label").to_owned(),
                    description: o.s("description").to_owned(),
                    recommended: o.flag("recommended") || o.flag("isRecommended"),
                })
                .collect();
            let form = QuestionForm {
                question: q.s("question").to_owned(),
                header: q.s("header").to_owned(),
                custom: options.is_empty() || !codex || q.flag("isOther"),
                multiple: !codex
                    && (q.flag("multiSelect")
                        || matches!(format, Format::Grok) && q.flag("multi_select")),
                index: i + 1,
                total: items.len(),
                options,
            };
            require(valid_form(&form), "protocol")?;
            Ok(form)
        })
        .collect()
}

pub(super) fn valid_form(form: &QuestionForm) -> bool {
    form.valid() && json!({"form":form}).to_string().len() < 65536
}

pub(super) fn safe_question(q: &Value) -> bool {
    ["isSecret", "secret", "sensitive", "writeOnly"]
        .iter()
        .all(|key| q[*key].is_null() || q[*key] == false)
        && q["url"].is_null()
        && q["format"] != "password"
}

impl Session {
    pub(super) fn question(
        &mut self,
        form: &QuestionForm,
        sink: &mut dyn Sink,
    ) -> Result<Option<QuestionAnswer>> {
        require(self.started && !self.opts.idle, "inactive")?;
        let value = sink.ask(Inquiry::Question(form), &mut || self.wire.check_open())?;
        Ok(form.answer(&value))
    }
}
