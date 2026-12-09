use crate::hierarchy::{display_text, session_name};
use dgl_core::{agent::Notice, i18n::t, model::RemoteState};
use std::sync::{Mutex, OnceLock};
static CLICKED: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
fn clicked(id: String) {
    CLICKED
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .push(id);
}
pub fn take_clicks() -> Vec<String> {
    std::mem::take(&mut *CLICKED.get_or_init(Default::default).lock().unwrap())
}

pub fn show(notice: &Notice, source: Option<(&str, &RemoteState)>) -> bool {
    platform::show(notice, title(notice, source))
}

fn title(notice: &Notice, source: Option<(&str, &RemoteState)>) -> String {
    let event = &notice.event;
    let host = display_text(source.map_or(&notice.endpoint, |(alias, _)| alias));
    let session = source.map_or_else(
        || display_text(&event.session),
        |(_, remote)| session_name(remote, &event.session),
    );
    let suffix = if event.actor == "parent" {
        ""
    } else {
        t("agent.subagent_suffix")
    };
    format!(
        "{} · {host} · {session} · {}{suffix}",
        event.agent.label(),
        event.pane
    )
}

#[cfg(target_os = "macos")]
#[path = "notifications/macos.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[path = "notifications/windows.rs"]
mod platform;
#[cfg(target_os = "linux")]
#[path = "notifications/linux.rs"]
mod platform;
pub use platform::{authorize, initialize};

#[cfg(test)]
mod tests {
    use super::*;
    use dgl_core::model::RemoteSession;

    #[test]
    fn title_uses_the_host_alias_and_event_session() {
        let mut notice: Notice = serde_json::from_value(serde_json::json!({
            "endpoint": "me@example:22", "read": false,
            "event": {"id": "e", "seq": 1, "server": "server", "run": "r", "actor": "parent",
                "session": "$2", "window": "@1", "pane": "%3", "agent": "Codex",
                "kind": "Response", "event": "Stop", "at": 1}
        }))
        .unwrap();
        let remote = RemoteState {
            sessions: vec![RemoteSession {
                id: "$2".into(),
                name: "배포".into(),
                attached: 0,
            }],
            ..Default::default()
        };
        let source = Some(("개발 서버", &remote));
        assert_eq!(title(&notice, source), "Codex · 개발 서버 · 배포 · %3");
        notice.event.session = "$9".into();
        assert_eq!(title(&notice, source), "Codex · 개발 서버 · $9 · %3");
        notice.event.actor = "child".into();
        assert_eq!(
            title(&notice, None),
            format!(
                "Codex · me@example:22 · $9 · %3{}",
                t("agent.subagent_suffix")
            )
        );
    }
}
