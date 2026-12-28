//! What every agent of a host account has spent and has left, side by side.
use super::{VibeHostOverview, VibeLimit, VibeUsage};
use crate::agent::{Agent, UsageLimit};
use crate::i18n::t;

impl VibeLimit {
    /// The HUD's limit, so both views name windows and resets the same way.
    pub fn limit(&self) -> UsageLimit {
        UsageLimit {
            id: self.window.clone(),
            label: (self.window == "credits").then(|| t("vibe.credits").into()),
            used_percent: Some(self.used),
            remaining_fraction: None,
            resets_at: self.resets_at.filter(|n| *n > 0.).map(|n| n as u64),
        }
    }

    pub fn remaining(&self) -> f64 {
        if self.used.is_finite() {
            (100. - self.used).clamp(0., 100.)
        } else {
            0.
        }
    }
}

impl VibeUsage {
    pub fn label(&self) -> &str {
        Agent::ALL
            .iter()
            .find(|a| a.key().eq_ignore_ascii_case(&self.agent))
            .map_or(&self.agent, |a| a.label())
    }

    /// One limit for every window: the model family with the least left.
    pub fn tightest(&self) -> Vec<&VibeLimit> {
        let mut found: Vec<&VibeLimit> = Vec::new();
        for limit in &self.limits {
            match found.iter_mut().find(|l| l.window == limit.window) {
                Some(best) if best.used < limit.used => *best = limit,
                Some(_) => (),
                None => found.push(limit),
            }
        }
        found
    }

    /// Seconds until the provider accepts this agent again, `None` if it does now.
    pub fn blocked_for(&self, now_ms: u64) -> Option<u64> {
        (self.blocked > 0.)
            .then(|| (self.blocked as u64).saturating_sub(now_ms / 1000))
            .filter(|n| *n > 0)
    }
}

impl VibeHostOverview {
    pub fn fallbacks(&self) -> &[serde_json::Value] {
        self.selected()
            .and_then(|p| p.settings["fallback"].as_array())
            .map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vibe::*;
    use serde_json::json;

    fn limit(window: &str, used: f64, scope: &str) -> VibeLimit {
        VibeLimit {
            window: window.into(),
            used,
            resets_at: Some(1000.),
            scope: scope.into(),
        }
    }

    #[test]
    fn every_window_shows_the_model_family_with_the_least_left() {
        let usage = VibeUsage {
            limits: vec![
                limit("five_hour", 10., "Gemini Models"),
                limit("seven_day", 70., "Gemini Models"),
                limit("five_hour", 40., "Claude and GPT models"),
                limit("seven_day", 20., "Claude and GPT models"),
            ],
            ..Default::default()
        };
        let shown: Vec<_> = usage
            .tightest()
            .iter()
            .map(|l| (l.window.as_str(), l.remaining()))
            .collect();
        assert_eq!(shown, [("five_hour", 60.), ("seven_day", 30.)]);
        assert_eq!(limit("seven_day", 130., "").remaining(), 0.);
        assert_eq!(limit("seven_day", f64::NAN, "").remaining(), 0.);
        assert_eq!(limit("30d", 1., "Spark").limit().title(), "30d");
        let named = |agent: &str| VibeUsage {
            agent: agent.into(),
            ..Default::default()
        };
        assert_eq!(named("Agy").label(), "AGY");
        assert_eq!(named("Other").label(), "Other");
        assert_eq!(limit("30d", 1., "").limit().resets_in_s(400_000), Some(600));
    }

    #[test]
    fn a_block_ends_by_itself_even_if_the_host_sends_nothing_new() {
        let usage = VibeUsage {
            blocked: 1000.,
            ..Default::default()
        };
        assert_eq!(usage.blocked_for(400_000), Some(600));
        assert_eq!(usage.blocked_for(1_000_000), None);
        assert_eq!(VibeUsage::default().blocked_for(0), None);
    }

    #[test]
    fn hosts_without_usage_or_fallbacks_still_open() {
        let state: VibeHostOverview = serde_json::from_value(json!({
            "installed":true,"project":"p","projects":[{"id":"p","settings":{"main":null}}],
            "tasks":[{"id":"t"}]
        }))
        .unwrap();
        assert!(state.usage.is_empty() && state.fallbacks().is_empty());
        assert!(state.tasks[0].origin.is_null());
        let state: VibeHostOverview = serde_json::from_value(json!({"usage":[
            {"agent":"Codex","sampled":0,"blocked":0,"blockedModels":[],
             "limits":[{"window":"seven_day","used":1,"resetsAt":null,"scope":""}],
             "week":{"input":10,"cached":4,"output":2}}],"checkingUsage":["Codex"]}))
        .unwrap();
        assert_eq!(state.usage[0].week.as_ref().unwrap().input, 10);
        assert!(state.usage[0].chat.is_none() && state.usage[0].limits[0].resets_at.is_none());
        assert_eq!(state.checking_usage, ["Codex"]);
    }
}
