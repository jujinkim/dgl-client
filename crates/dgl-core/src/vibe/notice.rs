//! Questions of running requests for the notification inbox. They are read with every
//! snapshot, and on their own every 5 seconds while no workspace is open.
use super::*;
use serde::{Deserialize, Serialize};

/// The inbox renews this on every pass, also from an app without a window.
const LEASE: Duration = Duration::from_secs(10);

/// Where the question is asked. A notice names it and leads there.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VibeChat {
    pub project: String,
    pub conversation: String,
    pub project_name: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct VibeQuestions {
    /// Some request on this host can still ask something.
    pub running: bool,
    pub open: Vec<(VibeChat, VibeAsk)>,
}

/// Identifies a visible chat for `Inbox::tick`. The same account can be open under two hosts,
/// so it does not name the host.
pub fn chat_key(conversation: &str) -> String {
    format!("vibe:{conversation}")
}

impl VibeHostOverview {
    pub(super) fn questions(&self) -> VibeQuestions {
        VibeQuestions {
            running: self.summaries.iter().any(VibeSummary::running),
            open: self
                .summaries
                .iter()
                .flat_map(|s| s.asks.iter().map(move |ask| (s, ask)))
                .map(|(s, ask)| {
                    let project = self.projects.iter().find(|p| p.id == s.project);
                    let chat = VibeChat {
                        project: s.project.clone(),
                        conversation: s.conversation.clone(),
                        project_name: project.map(|p| p.name.clone()).unwrap_or_default(),
                        name: s.name.clone(),
                    };
                    (chat, ask.clone())
                })
                .collect(),
        }
    }
}

impl Board {
    pub(super) fn followed(&mut self) -> bool {
        self.followed = self.followed.filter(|t| t.elapsed() < LEASE);
        self.followed.is_some()
    }

    pub(super) fn unused(&self) -> bool {
        self.requested.is_none() && self.followed.is_none()
    }
}

impl Client {
    /// What was last read from this host, or None before the first answer. With `follow` it is
    /// kept up to date without an open workspace. This never touches the workspace's own lease.
    pub fn questions(&self, follow: bool) -> Option<Arc<VibeQuestions>> {
        let mut board = self.board.lock().unwrap();
        if follow && board.followed.replace(Instant::now()).is_none() {
            self.wake.notify_one();
        }
        board.questions.clone()
    }
}
