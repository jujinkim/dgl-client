//! Only window lengths, percentages, reset times and bounded counts leave this module.
use crate::common::*;
use regex::Regex;
use std::sync::LazyLock;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tokens {
    pub input: i64,
    pub cached: i64,
    pub output: i64,
}
pub fn count(value: &Value) -> i64 {
    value
        .as_f64()
        .filter(|n| n.fract() == 0. && (0.0..=1.0e15).contains(n))
        .unwrap_or(0.) as i64
}
impl Tokens {
    pub fn read(value: &Value, fields: [&str; 3]) -> Self {
        let [input, cached, output] = fields.map(|k| count(&value[k]));
        Self {
            input,
            cached,
            output,
        }
    }
    pub fn sum(values: impl Iterator<Item = Self>) -> Self {
        values.fold(Self::default(), |a, b| a.zip(b, i64::saturating_add))
    }
    pub fn zip(self, other: Self, op: impl Fn(i64, i64) -> i64) -> Self {
        Self {
            input: op(self.input, other.input),
            cached: op(self.cached, other.cached),
            output: op(self.output, other.output),
        }
    }
    pub fn since(self, other: Self) -> Self {
        self.zip(other, |n, m| (n - m).max(0))
    }
}
pub fn epoch(value: &Value) -> Option<f64> {
    if let Some(t) = value.as_f64() {
        return (t > 0.).then_some(if t > 1e12 { t / 1000. } else { t });
    }
    let s = value.as_str()?;
    if s.len() > 64 {
        return None;
    }
    static ISO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^([0-9]{4}-[0-9]{2}-[0-9]{2})[T ]([0-9]{2}:[0-9]{2}(?::[0-9]{2})?)(?:[.,][0-9]+)?\s*([Zz]|[+-][0-9]{2}:?[0-9]{2})?$").unwrap()
    });
    let m = ISO.captures(s.trim())?;
    let zone = m.get(3).map_or("Z", |v| v.as_str());
    let time = format!(
        "{}T{}{}{}",
        &m[1],
        &m[2],
        if m[2].len() == 5 { ":00" } else { "" },
        zone
    );
    let t = time.parse::<jiff::Timestamp>().ok()?.as_second();
    (t > 0).then_some(t as f64)
}

fn window(seconds: f64) -> String {
    if seconds < 60. {
        "credits".into()
    } else if (seconds - 18000.).abs() < 60. {
        "five_hour".into()
    } else if (seconds - 604800.).abs() < 60. {
        "seven_day".into()
    } else {
        let (length, unit) = if seconds >= 86400. {
            (86400., "d")
        } else if seconds >= 3600. {
            (3600., "h")
        } else {
            (60., "m")
        };
        format!("{}{unit}", (seconds / length).round_ties_even() as u64)
    }
}
fn add(rows: &mut Vec<Value>, window: &str, used: &Value, resets: Option<f64>, scope: &str) {
    if let Some(n) = used.as_f64().filter(|n| (0.0..=1000.0).contains(n)) {
        let scope = if scope.chars().count() <= 64 && !scope.contains(char::is_control) {
            scope
        } else {
            ""
        };
        rows.push(json!({"window":window,"used":n,"resetsAt":resets,"scope":scope}));
    }
}

pub fn codex(data: &Value) -> Value {
    let mut rows = Vec::new();
    for (name, bucket) in data.as_object().into_iter().flatten() {
        for field in ["primary", "secondary"] {
            let item = &bucket[field];
            let scope = if name == "codex" {
                ""
            } else {
                bucket["limitName"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(name)
            };
            add(
                &mut rows,
                &window(item.f("windowDurationMins") * 60.),
                &item["usedPercent"],
                epoch(&item["resetsAt"]),
                scope,
            );
        }
    }
    Value::Array(rows)
}
pub fn claude(data: &Value) -> Value {
    let mut rows = Vec::new();
    for item in data["rate_limits"]["limits"].list() {
        let name = match item.s("group") {
            "session" => "five_hour",
            "weekly" => "seven_day",
            _ => continue,
        };
        let scope = item["scope"]
            .get("model")
            .filter(|v| !v.is_null())
            .unwrap_or(&item["scope"]);
        let scope = scope
            .as_str()
            .or_else(|| scope["display_name"].as_str())
            .unwrap_or(scope.s("id"));
        add(
            &mut rows,
            name,
            item.get("percent_precise").unwrap_or(&item["percent"]),
            epoch(&item["resets_at"]),
            scope,
        );
    }
    Value::Array(rows)
}
pub fn agy(report: &str) -> Value {
    static FAMILY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*[-*] \*\*(.{1,64}?)\*\*\s*$").unwrap());
    static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^\s*[-*] (Five Hour|Weekly) Limit Remaining: ([0-9.]{1,8})%(?: \(resets (\d{4}-\d\d-\d\d \d\d:\d\d)[^)]*\))?\s*$").unwrap()
    });
    let mut rows = Vec::new();
    let mut scope = "";
    for line in report.lines() {
        if let Some(m) = FAMILY.captures(line) {
            scope = m.get(1).unwrap().as_str();
        } else if let Some(m) = LIMIT.captures(line)
            && let Ok(percent) = m[2].parse::<f64>()
        {
            let resets = m
                .get(3)
                .and_then(|dt| jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M", dt.as_str()).ok())
                .and_then(|dt| jiff::tz::TimeZone::system().to_timestamp(dt).ok())
                .map(|t| t.as_second() as f64);
            let name = if &m[1] == "Five Hour" {
                "five_hour"
            } else {
                "seven_day"
            };
            add(
                &mut rows,
                name,
                &json!((100. - percent).max(0.)),
                resets,
                scope,
            );
        }
    }
    Value::Array(rows)
}
pub fn grok(data: &Value) -> Value {
    let mut rows = Vec::new();
    let period = &data["config"]["currentPeriod"];
    let end = epoch(&period["end"]);
    let span = end.zip(epoch(&period["start"])).map_or(0., |(a, b)| a - b);
    add(
        &mut rows,
        &window(span),
        &data["config"]["creditUsagePercent"],
        end,
        "",
    );
    Value::Array(rows)
}

pub fn exhausted(limits: &Value, model: &str) -> Option<f64> {
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new("[a-z]+|[0-9]+").unwrap());
    let model = model.to_ascii_lowercase();
    let words: std::collections::HashSet<_> = WORD.find_iter(&model).map(|m| m.as_str()).collect();
    limits
        .list()
        .iter()
        .filter(|item| {
            item.f("used") >= 100.
                && item
                    .s("scope")
                    .to_ascii_lowercase()
                    .replace(" and ", ",")
                    .split([',', '/'])
                    .any(|part| {
                        WORD.find_iter(part).all(|word| {
                            matches!(word.as_str(), "model" | "models")
                                || words.contains(word.as_str())
                        })
                    })
        })
        .map(|item| item.f("resetsAt"))
        .reduce(f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_windows_and_spent_model_scope() {
        let limits = codex(
            &json!({"codex":{"primary":{"usedPercent":8,"windowDurationMins":10080,"resetsAt":2000000000000_i64}},
            "other":{"limitName":"GPT-5.3-Spark","secondary":{"usedPercent":100,"windowDurationMins":43200}}}),
        );
        assert_eq!(limits[0]["window"], "seven_day");
        assert_eq!(limits[0]["resetsAt"], 2e9);
        assert_eq!(limits[1]["window"], "30d");
        assert_eq!(exhausted(&limits, "gpt-5.5"), None);
        assert_eq!(exhausted(&limits, "gpt-5.3-spark"), Some(0.));
        let c = claude(
            &json!({"rate_limits":{"limits":[{"group":"session","percent":39,"percent_precise":39.1,
            "resets_at":"2026-12-28T06:20:00+00:00"},{"group":"weekly","percent":"15"}]}}),
        );
        assert_eq!(c.list().len(), 1);
        assert_eq!(c[0]["resetsAt"], 1798438800.0);
        assert_eq!(c[0]["used"], 39.1);
        let a = agy(
            "- **Gemini Models**\n  - Five Hour Limit Remaining: 0% (resets 2026-12-28 15:33 KST)\n- **Claude and GPT models**\n  - Weekly Limit Remaining: 100%",
        );
        assert_eq!(a.list().len(), 2);
        assert!(exhausted(&a, "gemini-3-pro").is_some_and(|n| n > 0.));
        assert_eq!(exhausted(&a, "claude-sonnet"), None);
        let g = grok(
            &json!({"config":{"creditUsagePercent":61,"currentPeriod":{"start":"2026-12-21T00:00:00Z","end":"2026-12-28T00:00:00Z"}}}),
        );
        assert_eq!(g[0]["window"], "seven_day");
        assert!(grok(&Value::Null).list().is_empty());
        assert_eq!(window(18001.), "five_hour");
    }
    #[test]
    fn counts_ignore_malformed_telemetry() {
        for value in [
            json!(false),
            json!(1.5),
            json!("4"),
            json!(-1),
            json!(1e18),
            Value::Null,
        ] {
            assert_eq!(count(&value), 0);
        }
        assert_eq!(count(&json!(415)), 415);
    }
}
