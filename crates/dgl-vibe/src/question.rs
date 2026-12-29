//! The runner and the Rust client use the same form and answer contract.
//! A selection identifies a position in the original form, never a label
//! supplied by a client. Provider-specific values stay with the adapter.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Choice {
    pub label: String,
    pub description: String,
    pub recommended: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct QuestionForm {
    pub question: String,
    pub header: String,
    pub options: Vec<Choice>,
    pub multiple: bool,
    pub custom: bool,
    pub index: usize,
    pub total: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct QuestionAnswer {
    pub selected: Vec<usize>,
    pub text: String,
}

impl QuestionForm {
    pub fn valid(&self) -> bool {
        let clean = |s: &str| !s.contains('\0') && s.chars().count() <= 8192;
        (1..=16).contains(&self.total)
            && (1..=self.total).contains(&self.index)
            && clean(&self.question)
            && !self.question.trim().is_empty()
            && clean(&self.header)
            && (self.custom || !self.options.is_empty())
            && self.options.len() <= 64
            && self
                .options
                .iter()
                .all(|o| !o.label.trim().is_empty() && clean(&o.label) && clean(&o.description))
    }

    pub fn display(&self) -> String {
        let mut body = self.question.clone();
        for choice in &self.options {
            body.push_str("\n• ");
            body.push_str(&choice.label);
            if !choice.description.is_empty() {
                body.push_str(" — ");
                body.push_str(&choice.description);
            }
        }
        body
    }

    /// Older clients send one label or a free-form answer. Never split on
    /// punctuation, since a label may itself contain commas or line breaks.
    pub fn answer(&self, input: &Value) -> Option<QuestionAnswer> {
        if !self.valid() {
            return None;
        }
        let mut answer = if let Some(text) = input.as_str() {
            let mut matches = self
                .options
                .iter()
                .enumerate()
                .filter(|(_, o)| o.label == text);
            if let Some((i, _)) = matches.next() {
                // Legacy text cannot disambiguate identical display names.
                if matches.next().is_some() {
                    return None;
                }
                QuestionAnswer {
                    selected: vec![i],
                    ..Default::default()
                }
            } else {
                QuestionAnswer {
                    text: text.to_owned(),
                    ..Default::default()
                }
            }
        } else {
            serde_json::from_value::<QuestionAnswer>(input.clone()).ok()?
        };
        answer.text = answer.text.trim().to_owned();
        let ids = &answer.selected;
        if ids.is_empty() {
            if !self.custom || answer.text.is_empty() || answer.text.contains('\0') {
                return None;
            }
        } else if !answer.text.is_empty()
            || (!self.multiple && ids.len() != 1)
            || ids.len() > self.options.len()
            || ids.iter().any(|&i| i >= self.options.len())
            || ids.iter().collect::<BTreeSet<_>>().len() != ids.len()
        {
            return None;
        }
        (self.labels(&answer).join(", ").chars().count() <= 8192).then_some(answer)
    }

    pub fn labels<'a>(&'a self, answer: &'a QuestionAnswer) -> Vec<&'a str> {
        if answer.selected.is_empty() {
            vec![&answer.text]
        } else {
            answer
                .selected
                .iter()
                .map(|&i| self.options[i].label.as_str())
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validate_choices_without_parsing_user_prose() {
        let mut form = QuestionForm {
            question: "Pick".into(),
            index: 1,
            total: 1,
            options: ["a, b", "c"]
                .map(|label| Choice {
                    label: label.into(),
                    ..Default::default()
                })
                .into(),
            ..Default::default()
        };
        assert_eq!(form.answer(&json!("a, b")).unwrap().selected, [0]);
        for invalid in [
            json!("other"),
            json!(true),
            json!({}),
            json!({"text":"c"}),
            json!({"selected":[2]}),
            json!({"selected":[0,1]}),
            json!({"selected":[-1]}),
        ] {
            assert!(form.answer(&invalid).is_none());
        }
        form.multiple = true;
        form.custom = true;
        for invalid in [
            json!({"selected":[1,1]}),
            json!({"selected":[0],"text":"b"}),
            json!({"text":" "}),
            json!({"text":"x".repeat(8193)}),
        ] {
            assert!(form.answer(&invalid).is_none());
        }
        let answer = form.answer(&json!({"selected":[1,0]})).unwrap();
        assert_eq!(form.labels(&answer), ["c", "a, b"]);
        assert_eq!(form.answer(&json!({"text":" new "})).unwrap().text, "new");
        form.options[1].label = "a, b".into();
        assert!(form.answer(&json!("a, b")).is_none());
        assert_eq!(form.answer(&json!({"selected":[1]})).unwrap().selected, [1]);
    }
}
