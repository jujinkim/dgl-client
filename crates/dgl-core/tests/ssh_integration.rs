use dgl_core::{
    Error,
    command::Operation,
    connection::{Action, Connection, Phase},
    flow::OutputEvent,
    model::{AuthKind, Credential, HostProfile},
    ssh,
};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::Duration,
};
fn fixture(key: &str) -> (HostProfile, Credential, String) {
    let host = HostProfile {
        id: "fixture".into(),
        alias: "fixture".into(),
        hostname: "127.0.0.1".into(),
        port: std::env::var("DGL_TEST_PORT").unwrap().parse().unwrap(),
        username: std::env::var("DGL_TEST_USER").unwrap(),
        auth: AuthKind::PrivateKey,
        credential_ref: "fixture".into(),
        favorite: false,
        last_connected: 0,
        last_session: None,
        last_pane: None,
    };
    let c = Credential {
        private_key: std::fs::read_to_string(std::env::var(key).unwrap()).unwrap(),
        passphrase: if key == "DGL_TEST_ENCRYPTED_FILE" {
            std::env::var("DGL_TEST_PASSPHRASE").unwrap()
        } else {
            String::new()
        },
        password: String::new(),
    };
    (host, c, std::env::var("DGL_TEST_FINGERPRINT").unwrap())
}
async fn phase(c: &Connection, expected: Phase) {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let s = c.state();
            if s.phase == expected {
                return;
            }
            assert!(
                !matches!(s.phase, Phase::Failed | Phase::Closed),
                "{:?}",
                s.error
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{expected:?} timeout: {:?}", c.state()));
}
async fn completion(c: &Connection, id: u64) {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            for result in c.completions() {
                if result.request_id == id {
                    assert_eq!(result.error, None, "request {id}");
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}
/// Subscribes and acknowledges every output event, recording them until the task is aborted.
fn drain(c: &Arc<Connection>) -> (Arc<Mutex<Vec<OutputEvent>>>, tokio::task::JoinHandle<()>) {
    let subscription = c.output().subscribe().unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let recorded = events.clone();
    let output = c.output();
    let task = tokio::spawn(async move {
        loop {
            while let Ok(Some(e)) = output.poll(subscription) {
                output.ack(subscription, e.sequence).unwrap();
                recorded.lock().unwrap().push(e);
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    });
    (events, task)
}

#[tokio::test]
#[ignore = "requires scripts/integration.py --agent-home; simulated hook producer, real SSH/tmux"]
async fn agent_hidden_panes_baseline_events_navigation_and_process_exit() {
    for (service, executable) in [
        (dgl_core::agent::Agent::Codex, "codex"),
        (dgl_core::agent::Agent::Claude, "claude"),
        (dgl_core::agent::Agent::Agy, "agy"),
        (dgl_core::agent::Agent::Grok, "grok"),
    ] {
        agent_hidden_pane_case(service, executable).await;
    }
}

#[tokio::test]
#[ignore = "requires scripts/integration.py --agent-home; two real tmux sessions"]
async fn refreshing_then_losing_a_session_keeps_observing_the_other() {
    let root = std::path::PathBuf::from(std::env::var("DGL_TEST_ROOT").unwrap());
    assert!(root.join("home").exists(), "use --agent-home");
    let dir = root.join("badge-test");
    std::fs::create_dir(&dir).unwrap();
    let cli = dir.join("codex");
    let source = dir.join("cli.c");
    std::fs::write(
        &source,
        "#include <unistd.h>\nint main(void) { pause(); }\n",
    )
    .unwrap();
    assert!(
        std::process::Command::new("cc")
            .arg(&source)
            .arg("-o")
            .arg(&cli)
            .status()
            .unwrap()
            .success()
    );
    let tmux = |args: &[&str]| {
        let output = std::process::Command::new(std::env::var("DGL_TEST_TMUX_WRAPPER").unwrap())
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let open = |name| {
        tmux(&[
            "new-session",
            "-d",
            "-P",
            "-F",
            "#{session_id}|#{pane_id}",
            "-s",
            name,
            cli.to_str().unwrap(),
        ])
    };
    let active = open("badge-active");
    let sibling = open("badge-sibling");
    let (session, pane) = active.split_once('|').unwrap();
    let (other_session, other_pane) = sibling.split_once('|').unwrap();
    let (mut host, credential, fingerprint) = fixture("DGL_TEST_KEY_FILE");
    host.last_session = Some(session.to_owned());
    let c = Connection::start(host, credential, Some(fingerprint));
    phase(&c, Phase::Ready).await;
    let codex = Some(dgl_core::agent::Agent::Codex);
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let state = c.state();
            let now = dgl_core::agent::now_ms();
            if !state.agents.server.is_empty()
                && state.agents.agent_in_pane(pane, now) == codex
                && state.agents.agent_in_pane(other_pane, now) == codex
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    // A writer can hold the event DB during a refresh. A failed helper poll must
    // not replace the other session's recent observation with a basic-poll run.
    let database = root.join("home/.local/share/dgl-agent/v1/events.sqlite");
    std::fs::create_dir_all(database.parent().unwrap()).unwrap();
    let server = c.state().agents.server.clone();
    assert!(!server.is_empty());
    let mut writer = tokio::process::Command::new("python3")
        .args([
            "-c",
            r"
import pathlib, sqlite3, sys, time
path = pathlib.Path(sys.argv[1])
existed = path.exists()
db = sqlite3.connect(path)
db.execute('BEGIN EXCLUSIVE')
time.sleep(4)
db.close()
if not existed:
    path.unlink()
",
        ])
        .arg(&database)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    completion(&c, c.action(Action::Refresh).unwrap()).await;
    while writer.try_wait().unwrap().is_none() {
        let state = c.state();
        assert_eq!(state.agents.server, server);
        assert_eq!(
            state
                .agents
                .agent_in_pane(other_pane, dgl_core::agent::now_ms()),
            codex
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(writer.wait().await.unwrap().success());
    tmux(&["kill-session", "-t", session]);
    phase(&c, Phase::MissingSession).await;
    let previous_poll = c.state().agents.observed_at;
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let state = c.state();
            let now = dgl_core::agent::now_ms();
            assert_eq!(state.agents.agent_in_pane(other_pane, now), codex);
            if state.agents.observed_at > previous_poll
                && state.agents.agent_in_pane(pane, now).is_none()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    c.close();
    c.join().await;
    tmux(&["kill-session", "-t", other_session]);
}

async fn agent_hidden_pane_case(service: dgl_core::agent::Agent, executable: &str) {
    use dgl_core::agent::{self, Kind};
    let root = std::path::PathBuf::from(std::env::var("DGL_TEST_ROOT").unwrap());
    // Refuse to write an observer database into the real home; a silent skip would read as a pass.
    assert!(
        root.join("home").exists(),
        "run through scripts/integration.py --agent-home"
    );
    let helper = root.join("observer.py");
    std::fs::write(&helper, agent::HELPER).unwrap();
    let trigger = root.join("emit-stop");
    let wrapper = std::env::var("DGL_TEST_TMUX_WRAPPER").unwrap();
    let payload = match service {
        agent::Agent::Agy => {
            serde_json::json!({"conversationId":"root", "transcriptPath":"/fixture/.gemini/antigravity-cli/brain/root/logs/transcript.jsonl", "terminationReason":"model_stop", "fullyIdle":true})
        }
        agent::Agent::Grok => serde_json::json!({"sessionId":"root", "hookEventName":"stop"}),
        _ => serde_json::json!({"session_id":"fixture", "hook_event_name":"Stop"}),
    };
    let expected_home = dgl_core::command::quote(root.join("home").to_str().unwrap()).unwrap();
    let command = format!(
        "test \"$HOME\" = {expected_home} && printf '%s' {} | python3 {} record --agent {service:?} --event Stop --tmux {}",
        dgl_core::command::quote(&payload.to_string()).unwrap(),
        dgl_core::command::quote(helper.to_str().unwrap()).unwrap(),
        dgl_core::command::quote(&wrapper).unwrap()
    );
    let first_command = if service == agent::Agent::Agy {
        command.replace("--event Stop", "--event SessionStart")
    } else {
        command.clone()
    };
    let source = format!(
        "#include <unistd.h>\n#include <stdlib.h>\nint main(void){{ int started=0; for(;;){{ if(access({},F_OK)==0){{system(started?{}:{});started=1;unlink({});}} usleep(100000); }} }}",
        serde_json::to_string(trigger.to_str().unwrap()).unwrap(),
        serde_json::to_string(&command).unwrap(),
        serde_json::to_string(&first_command).unwrap(),
        serde_json::to_string(trigger.to_str().unwrap()).unwrap()
    );
    std::fs::write(root.join("producer.c"), source).unwrap();
    assert!(
        std::process::Command::new("cc")
            .args([
                root.join("producer.c").to_str().unwrap(),
                "-o",
                root.join(executable).to_str().unwrap()
            ])
            .status()
            .unwrap()
            .success()
    );
    let (mut host, credential, fingerprint) = fixture("DGL_TEST_KEY_FILE");
    let mut inspector = ssh::connect(
        &host,
        &credential,
        Some(fingerprint.clone()),
        Arc::new(Mutex::new(None)),
    )
    .await
    .unwrap();
    inspector.discover().await.unwrap();
    inspector
        .execute_tmux(
            &dgl_core::command::Command::new(&Operation::NewSession {
                name: "agents".into(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let (code, rows) = inspector
        .execute(&format!(
            "{} list-panes -t agents -F '#{{session_id}}|#{{window_id}}|#{{pane_id}}'",
            dgl_core::command::quote(&wrapper).unwrap()
        ))
        .await
        .unwrap();
    assert_eq!(code, 0);
    let row = String::from_utf8(rows).unwrap();
    let ids: Vec<_> = row.trim().split('|').collect();
    let (code, env) = inspector
        .execute(&format!(
            "test \"$HOME\" = {expected_home} && {} show-environment -g HOME",
            dgl_core::command::quote(&wrapper).unwrap()
        ))
        .await
        .unwrap();
    assert_eq!(code, 0, "SSH must use the private home");
    assert_eq!(
        String::from_utf8(env).unwrap().trim(),
        format!("HOME={}", root.join("home").display()),
        "tmux must use the private home before the first fixture hook"
    );
    host.last_session = Some(ids[0].into());
    host.last_pane = Some(ids[2].into());
    let (code, hidden) = inspector
        .execute(&format!(
            "{} new-window -t {} -P -F '#{{pane_id}}' {}",
            dgl_core::command::quote(&wrapper).unwrap(),
            dgl_core::command::target(ids[0], '$').unwrap(),
            dgl_core::command::quote(root.join(executable).to_str().unwrap()).unwrap()
        ))
        .await
        .unwrap();
    assert_eq!(code, 0);
    let hidden = String::from_utf8(hidden).unwrap().trim().to_string();
    let c = Connection::start(host.clone(), credential.clone(), Some(fingerprint.clone()));
    phase(&c, Phase::Ready).await;
    // No output subscription at all: the separate observer must still collect hidden windows.
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if c.state()
                .agents
                .observations
                .iter()
                .any(|o| o.pane == hidden)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    assert!(c.state().agents.events.is_empty());
    // Exercise the same fallback used when Python is absent. This path only
    // executes tmux and ps and cannot claim a detailed hook observation.
    let basic = agent::basic_snapshot(&inspector).await.unwrap();
    assert!(
        basic
            .observations
            .iter()
            .any(|o| o.pane == hidden && o.agent == service)
    );
    assert!(
        basic
            .observations
            .iter()
            .all(|o| o.last.is_none() && o.supported.is_empty())
    );
    assert!(basic.events.is_empty());
    // One helper process, started once, answers successive polls.
    let mut observer = agent::Observer::start(&inspector).await.unwrap();
    for _ in 0..2 {
        let reply = observer.poll(0, "").await.unwrap();
        assert!(reply.get("server").is_some(), "{reply}");
    }
    observer.close().await;
    // The first service creates the DB; later services use its existing epoch.
    let had_database = root
        .join("home/.local/share/dgl-agent/v1/events.sqlite")
        .exists();
    std::fs::write(&trigger, b"1").unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if c.state()
                .agents
                .observations
                .iter()
                .any(|o| o.last.is_some())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    if !had_database {
        assert!(c.state().agents.events.is_empty(), "{service:?}");
    }
    let first_cursor = c.state().agents.cursor;
    std::fs::write(&trigger, b"2").unwrap();
    let event = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Some(e) = c
                .state()
                .agents
                .events
                .iter()
                .find(|e| e.seq > first_cursor)
            {
                break e.clone();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(event.kind, Kind::Response);
    assert_eq!(event.agent, service);
    assert_eq!(event.pane, hidden);
    assert!(
        c.state()
            .agents
            .observations
            .iter()
            .any(|o| o.pane == hidden && o.agent == service && o.phase == agent::LivePhase::Idle)
    );
    // The ordinary client selected this window while creating it; GUI follows that session selection.
    assert!(c.state().remote.panes.iter().any(|p| p.id == hidden));
    completion(
        &c,
        c.action(Action::SelectTarget {
            session: event.session.clone(),
            window: Some(event.window.clone()),
            pane: Some(event.pane.clone()),
        })
        .unwrap(),
    )
    .await;
    assert_eq!(c.state().pane.as_ref(), Some(&hidden));
    let restored = Connection::start(host, credential, Some(fingerprint));
    phase(&restored, Phase::Ready).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(restored.state().agents.events.is_empty());
    let (code, _) = inspector
        .execute(&format!(
            "{} respawn-pane -k -t {} {}",
            dgl_core::command::quote(&wrapper).unwrap(),
            dgl_core::command::target(&hidden, '%').unwrap(),
            dgl_core::command::quote(root.join(executable).to_str().unwrap()).unwrap()
        ))
        .await
        .unwrap();
    assert_eq!(code, 0);
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if c.state().agents.observations.iter().any(|o| {
                o.pane == hidden && o.run != event.run && o.last.is_none() && o.supported.is_empty()
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    inspector
        .execute_tmux(
            &dgl_core::command::Command::new(&Operation::KillPane {
                target: hidden.clone(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if !c
                .state()
                .agents
                .observations
                .iter()
                .any(|o| o.pane == hidden)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    c.close();
    restored.close();
    c.join().await;
    restored.join().await;
    inspector
        .execute_tmux(
            &dgl_core::command::Command::new(&Operation::KillSession {
                target: ids[0].into(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    inspector.close().await;
}
#[tokio::test]
#[ignore = "requires scripts/integration.py --agent-home; opt-in runner on a private account fixture"]
async fn vibe_host_consent_and_handoff() {
    use dgl_core::vibe::VibeHostOverview;
    use serde_json::{Value, json};
    let root = std::path::PathBuf::from(std::env::var("DGL_TEST_ROOT").unwrap());
    let home = root.join("home");
    assert!(home.is_dir(), "use --agent-home");
    let db = home.join(".local/share/dgl-vibe/v1/vibe.sqlite");
    async fn ready(c: &Connection) -> VibeHostOverview {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let state = c.vibe().overview(0, false).unwrap();
                if state.connected && !state.busy {
                    return state;
                }
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
        })
        .await
        .unwrap()
    }
    async fn submit(c: &Connection, q: Value) -> VibeHostOverview {
        let id = c.vibe_request(ready(c).await.version, q).unwrap();
        let state = ready(c).await;
        assert!(state.error.is_empty(), "{}", state.error);
        assert_eq!(state.ack, id);
        state
    }
    // Keep the upstream open for one final request, but withhold its reply.
    // The next transport connects to the same disposable host normally.
    let (mut host, credential, fingerprint) = fixture("DGL_TEST_KEY_FILE");
    let port = host.port;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    host.port = listener.local_addr().unwrap().port();
    let (hold, pause) = tokio::sync::oneshot::channel();
    let (cut, disconnect) = tokio::sync::oneshot::channel();
    let proxy = tokio::spawn(async move {
        {
            let (mut client, _) = listener.accept().await.unwrap();
            let mut remote = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            let (mut input, mut output) = client.split();
            let (mut replies, mut requests) = remote.split();
            tokio::select! {
                _ = tokio::io::copy(&mut input, &mut requests) => (),
                _ = async {
                    tokio::select! {
                        biased;
                        _ = pause => (),
                        _ = tokio::io::copy(&mut replies, &mut output) => return,
                    }
                    let _ = disconnect.await;
                } => (),
            }
        }
        let (mut client, _) = listener.accept().await.unwrap();
        let mut remote = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let _ = tokio::io::copy_bidirectional(&mut client, &mut remote).await;
    });
    let c = Connection::start(host, credential, Some(fingerprint));
    phase(&c, Phase::Selecting).await;
    let state = ready(&c).await;
    assert!(!state.installed && !db.exists());
    assert!(
        c.vibe_request(state.version, json!({"op":"install"}))
            .is_err()
    );
    assert!(
        submit(&c, json!({"op":"install","confirmed":true}))
            .await
            .installed
    );
    assert!(db.exists());
    let folder = home.join("reconnect");
    std::fs::create_dir(&folder).unwrap();
    let project = submit(&c, json!({"op":"register","text":folder}))
        .await
        .project;
    let state = submit(&c, json!({"op":"new","text":"private conversation"})).await;
    assert_eq!(state.chat().unwrap().name, "private conversation");
    let file = folder.join("editor.txt");
    std::fs::write(&file, b"\xef\xbb\xbfold\r\n").unwrap();
    let doc = submit(&c, json!({"op":"file","name":"editor.txt"}))
        .await
        .detail
        .unwrap()
        .document
        .unwrap();
    assert_eq!(doc.text, "old\n");
    let request = json!({"op":"save","name":"editor.txt","revision":doc.revision,"text":"new\n","newline":doc.newline,"bom":doc.bom});
    let saved = submit(&c, request.clone())
        .await
        .detail
        .unwrap()
        .document
        .unwrap();
    assert_ne!(saved.revision, doc.revision);
    assert_eq!(std::fs::read(&file).unwrap(), b"\xef\xbb\xbfnew\r\n");
    std::fs::write(&file, "external").unwrap();
    let id = c.vibe_request(ready(&c).await.version, request).unwrap();
    let changed = ready(&c).await;
    assert_ne!(changed.ack, id);
    assert!(!changed.error.is_empty());
    let external = changed.detail.unwrap().document.unwrap();
    assert_eq!(external.text, "external");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "external");
    assert!(
        !serde_json::to_string(&c.state().view())
            .unwrap()
            .contains("private conversation")
    );
    let (host, credential, fingerprint) = fixture("DGL_TEST_KEY_FILE");
    let second = Connection::start(host, credential, Some(fingerprint));
    phase(&second, Phase::Selecting).await;
    let handoff = submit(
        &second,
        json!({"op":"snapshot","project":project,"latest":true}),
    )
    .await;
    assert_eq!(handoff.chat().unwrap().name, "private conversation");
    let generation = c.state().generation.connection;
    let before = ready(&c).await;
    let edit = json!({"op":"save","name":"editor.txt","revision":external.revision,
        "text":"saved without reply","newline":external.newline,"bom":external.bom});
    assert_eq!(
        second.vibe_request(before.version, edit.clone()),
        Err(Error::StaleGeneration)
    );
    hold.send(()).unwrap();
    let lost = c.vibe_request(before.version, edit.clone()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while std::fs::read_to_string(&file).unwrap() != "saved without reply" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(c.vibe().overview(0, false).unwrap().busy);
    cut.send(()).unwrap();
    // Selection-only connections have no attached terminal to signal EOF.
    let _ = c.action(Action::CheckConnection);
    tokio::time::timeout(Duration::from_secs(20), async {
        while c.state().generation.connection == generation {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        c.vibe_request(before.version, edit.clone()),
        Err(Error::StaleGeneration)
    );
    phase(&c, Phase::Selecting).await;
    let restored = ready(&c).await;
    assert_eq!(restored.project, project);
    assert_eq!(restored.conversation, handoff.conversation);
    assert_eq!(restored.error, dgl_core::i18n::t("vibe.uncertain"));
    assert!(restored.ack.is_empty());
    assert_ne!(restored.ack, lost);
    let read = json!({"op":"file","name":"editor.txt"});
    let peer = submit(&second, read.clone())
        .await
        .detail
        .unwrap()
        .document
        .unwrap();
    let own = submit(&c, read).await;
    assert_eq!(peer.text, "saved without reply");
    assert_eq!(own.detail.unwrap().document.unwrap(), peer);
    // With the workspace closed its lease ends and only the questions keep coming.
    let count = |asks: usize, status: &str| {
        let status = std::process::Command::new("python3")
            .arg("-c")
            .arg(
                r#"import sqlite3, sys
with sqlite3.connect(sys.argv[1], timeout=10) as db:
    db.execute("DELETE FROM run WHERE id='asks'")
    if sys.argv[3] != '-':
        db.execute("INSERT INTO run(id,conversation,status,settings,goal) VALUES('asks',?,?,'{\"main\":{\"agent\":\"Claude\"}}','fixture')",
            (sys.argv[2], sys.argv[3]))
    for i in range(int(sys.argv[4])):
        db.execute("INSERT INTO approval(id,run,task,kind,body) VALUES(?,'asks','','permission','{}')", ('ask' + str(i),))"#,
            )
            .args([
                db.to_str().unwrap(),
                handoff.conversation.as_str(),
                status,
                &asks.to_string(),
            ])
            .status()
            .unwrap();
        assert!(status.success());
    };
    c.vibe().questions(true);
    tokio::time::sleep(Duration::from_secs(5)).await;
    count(1, "waiting");
    let followed = tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            let read = c.vibe().questions(true).unwrap();
            if !read.open.is_empty() {
                break read;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .unwrap();
    assert!(followed.running);
    let (chat, ask) = &followed.open[0];
    assert_eq!(
        (chat.project_name.as_str(), chat.name.as_str()),
        ("reconnect", "private conversation")
    );
    assert_eq!((ask.id.as_str(), ask.agent.as_str()), ("ask0", "Claude"));
    let back = c.vibe().overview(0, false).unwrap();
    assert!(!back.connected);
    count(0, "-");
    assert_eq!(ready(&c).await.conversation, handoff.conversation);
    c.close();
    assert_eq!(c.vibe_request(own.version, edit), Err(Error::Closed));
    c.join().await;
    proxy.abort();
    // Use a separate, disposable chat. The Android smoke test reuses the
    // original conversation after this test, so keep it empty.
    let logs = submit(&second, json!({"op":"new","text":"log history fixture"})).await;
    let seeded = std::process::Command::new("python3")
        .arg("-c")
        .arg(
            r#"import sqlite3, sys
with sqlite3.connect(sys.argv[1]) as db:
    db.execute("INSERT INTO run(id,conversation,status,settings,goal) VALUES('history',?,'done','{}','fixture')", (sys.argv[2],))
    db.executemany("INSERT INTO event(conversation,task,kind,body) VALUES(?,'','tool',?)",
        [(sys.argv[2], str(i) + '\n' + '한'*260 + 'tail') for i in range(301)])"#,
        )
        .arg(&db)
        .arg(&logs.conversation)
        .status()
        .unwrap();
    assert!(seeded.success());
    async fn home_ready(c: &Connection) -> VibeHostOverview {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let s = c.vibe().overview(0, true).unwrap();
                if s.connected && !s.home_loading && !s.home_events.is_empty() {
                    assert!(s.home_error.is_empty(), "{}", s.home_error);
                    return s;
                }
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
        })
        .await
        .unwrap()
    }
    let preview = home_ready(&second).await;
    assert_eq!(preview.home_events.len(), 120);
    assert!(preview.home_older);
    let last = preview.home_events.last().unwrap();
    assert!(last.truncated && last.body.chars().count() == 240);
    second
        .vibe_request(preview.version, json!({"op":"homeBody","seqs":[last.seq]}))
        .unwrap();
    let full = home_ready(&second).await;
    assert!(full.home_events.last().unwrap().body.ends_with("tail"));
    second
        .vibe_request(full.version, json!({"op":"homeOlder"}))
        .unwrap();
    let page = home_ready(&second).await;
    assert!(page.home_older && page.home_events.len() == 240);
    second
        .vibe_request(page.version, json!({"op":"homeOlder"}))
        .unwrap();
    let older = home_ready(&second).await;
    assert!(!older.home_older && older.home_events.len() == 301);
    assert_eq!(older.ack, logs.ack);
    assert_eq!(older.conversation, logs.conversation);
    assert_eq!(older.messages, preview.messages);
    let chat = submit(
        &second,
        json!({"op":"snapshot","project":project,"conversation":logs.conversation}),
    )
    .await;
    assert!(chat.older && chat.events.len() == 300);
    let all = submit(&second, json!({"op":"older"})).await;
    assert!(!all.older && all.events.len() == 301);
    assert!(all.events.windows(2).all(|w| w[0].seq < w[1].seq));
    assert_eq!(all.home_events, older.home_events);
    assert_eq!(all.conversation, logs.conversation);
    let cleared = submit(&second, json!({"op":"delete","confirmed":true})).await;
    assert!(cleared.home_events.is_empty() && !cleared.home_older);
    assert_eq!(cleared.conversations.len(), 1);
    assert_eq!(cleared.conversations[0].id, handoff.conversation);
    second.close();
    second.join().await;
}

#[tokio::test]
#[ignore = "requires scripts/integration.py disposable OpenSSH/tmux"]
async fn ssh_preset_starts_in_the_literal_remote_directory() {
    let (host, credential, fingerprint) = fixture("DGL_TEST_KEY_FILE");
    let mut inspector = ssh::connect(
        &host,
        &credential,
        Some(fingerprint.clone()),
        Arc::new(Mutex::new(None)),
    )
    .await
    .unwrap();
    assert!(inspector.discover().await.unwrap());
    let temp = tempfile::tempdir().unwrap();
    let directory = temp
        .path()
        .canonicalize()
        .unwrap()
        .join("work '$HOME #{pane_id};");
    std::fs::create_dir(&directory).unwrap();
    let name = "preset 'work#;";
    let c = Connection::start(host, credential, Some(fingerprint));
    phase(&c, Phase::Selecting).await;
    let request = c
        .action(Action::OpenPreset {
            name: name.into(),
            directory: directory.to_str().unwrap().into(),
            generation: c.state().generation.connection,
        })
        .unwrap();
    completion(&c, request).await;
    let session = c
        .state()
        .remote
        .sessions
        .iter()
        .find(|s| s.name == name)
        .unwrap()
        .id
        .clone();
    let (code, path) = inspector
        .execute(&format!(
            "{} display-message -p -t {} '#{{pane_current_path}}'",
            dgl_core::command::quote(inspector.tmux.as_deref().unwrap()).unwrap(),
            dgl_core::command::target(&session, '$').unwrap()
        ))
        .await
        .unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        String::from_utf8(path).unwrap().trim_end_matches('\n'),
        directory.to_str().unwrap()
    );
    completion(
        &c,
        c.action(Action::Manage {
            operation: Operation::KillSession { target: session },
        })
        .unwrap(),
    )
    .await;
    inspector.close().await;
    c.close();
    c.join().await;
}
#[tokio::test]
#[ignore = "requires scripts/integration.py disposable OpenSSH/tmux"]
async fn isolated_auth_management_input_reconnect() {
    let (host, credential, fingerprint) = fixture("DGL_TEST_KEY_FILE");
    for trusted in [None, Some("SHA256:changed".into())] {
        let observed = Arc::new(Mutex::new(None));
        let result = ssh::connect(&host, &credential, trusted.clone(), observed.clone()).await;
        assert_eq!(
            result.err(),
            Some(if trusted.is_none() {
                Error::HostKeyUnknown
            } else {
                Error::HostKeyChanged
            })
        );
        assert_eq!(*observed.lock().unwrap(), Some(fingerprint.clone()));
    }
    for key in [
        "DGL_TEST_KEY_FILE",
        "DGL_TEST_RSA_FILE",
        "DGL_TEST_ENCRYPTED_FILE",
    ] {
        let (h, c, f) = fixture(key);
        ssh::connect(&h, &c, Some(f), Arc::new(Mutex::new(None)))
            .await
            .unwrap()
            .close()
            .await;
    }
    let mut bad = credential.clone();
    bad.private_key = "invalid private key".into();
    assert_eq!(
        ssh::connect(
            &host,
            &bad,
            Some(fingerprint.clone()),
            Arc::new(Mutex::new(None))
        )
        .await
        .err(),
        Some(Error::Authentication)
    );
    let mut inspector = ssh::connect(
        &host,
        &credential,
        Some(fingerprint.clone()),
        Arc::new(Mutex::new(None)),
    )
    .await
    .unwrap();
    assert!(inspector.discover().await.unwrap());
    // A private forwarding socket lets us interrupt transport without killing tmux.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let mut forwarded = host.clone();
    forwarded.port = listener.local_addr().unwrap().port();
    let bridges = Arc::new(Mutex::new(Vec::<tokio::task::AbortHandle>::new()));
    let bridge_list = bridges.clone();
    let remote_port = host.port;
    let proxy = tokio::spawn(async move {
        loop {
            let (mut client, _) = listener.accept().await.unwrap();
            let task = tokio::spawn(async move {
                let mut server = tokio::net::TcpStream::connect(("127.0.0.1", remote_port))
                    .await
                    .unwrap();
                let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
            });
            bridge_list.lock().unwrap().push(task.abort_handle());
        }
    });
    let c = Connection::start(forwarded, credential.clone(), Some(fingerprint.clone()));
    let sub = c.output().subscribe().unwrap();
    phase(&c, Phase::Selecting).await;
    completion(
        &c,
        c.action(Action::Manage {
            operation: Operation::NewSession {
                name: "rust candidate;".into(),
            },
        })
        .unwrap(),
    )
    .await;
    let session = c
        .state()
        .remote
        .sessions
        .iter()
        .find(|s| s.name == "rust candidate;")
        .unwrap()
        .id
        .clone();
    completion(
        &c,
        c.action(Action::SelectSession {
            id: session.clone(),
        })
        .unwrap(),
    )
    .await;
    phase(&c, Phase::Ready).await;
    let target = c.target().unwrap();
    let pane = target.pane_id.clone();
    let pid_command = format!(
        "{} display-message -p -t {} '#{{pane_pid}}'",
        dgl_core::command::quote(inspector.tmux.as_deref().unwrap()).unwrap(),
        dgl_core::command::target(&pane, '%').unwrap()
    );
    let (_, pid) = inspector.execute(&pid_command).await.unwrap();
    let mut kinds = vec![];
    while let Some(e) = c.output().poll(sub).unwrap() {
        kinds.push(e.kind);
        c.output().ack(sub, e.sequence).unwrap();
    }
    assert_eq!(kinds.first(), Some(&dgl_core::flow::OutputKind::Resize));
    assert!(kinds.contains(&dgl_core::flow::OutputKind::ResetEnd));
    completion(
        &c,
        c.input(target.clone(), b"printf 'RUST_CANDIDATE_OK\\n'\r".to_vec())
            .unwrap(),
    )
    .await;
    let mut output = vec![];
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            while let Some(e) = c.output().poll(sub).unwrap() {
                output.extend(e.bytes);
                c.output().ack(sub, e.sequence).unwrap();
            }
            if String::from_utf8_lossy(&output).contains("RUST_CANDIDATE_OK") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    // Keys queued behind one in flight share its write, and a paste longer than one
    // write continues in order; the echo is lowercase and has no count.
    let mut typed = vec![b"printf '%s:' ".to_vec()];
    typed.extend((b'a'..=b'z').map(|b| vec![b]));
    typed.push(b" | tr a-z A-Z; printf %s ".to_vec());
    typed.push(vec![b'q'; 6000]);
    typed.push(b" | wc -c\r".to_vec());
    let mut ids: HashSet<_> = typed
        .into_iter()
        .map(|bytes| c.input(target.clone(), bytes).unwrap())
        .collect();
    output.clear();
    // The echo is drained meanwhile: a full output queue stalls the replies.
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            for result in c.completions() {
                assert_eq!(result.error, None, "request {}", result.request_id);
                ids.remove(&result.request_id);
            }
            while let Some(e) = c.output().poll(sub).unwrap() {
                output.extend(e.bytes);
                c.output().ack(sub, e.sequence).unwrap();
            }
            let text = String::from_utf8_lossy(&output);
            if ids.is_empty()
                && text.contains("ABCDEFGHIJKLMNOPQRSTUVWXYZ:")
                && text.contains("6000")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("queued and long input arrives once and in order");
    completion(
        &c,
        c.action(Action::Manage {
            operation: Operation::Split {
                target: pane.clone(),
                horizontal: true,
            },
        })
        .unwrap(),
    )
    .await;
    assert_eq!(c.state().remote.panes.len(), 2);
    assert_eq!(
        c.input(target.clone(), b"no replay".to_vec()),
        Err(Error::StaleGeneration)
    );
    let drain_output = c.output();
    let drain = tokio::spawn(async move {
        loop {
            while let Ok(Some(event)) = drain_output.poll(sub) {
                let _ = drain_output.ack(sub, event.sequence);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    let generation = c.state().generation.connection;
    for bridge in bridges.lock().unwrap().drain(..) {
        bridge.abort();
    }
    phase(&c, Phase::Reconnecting).await;
    assert_eq!(
        c.input(target.clone(), b"never replay this".to_vec()),
        Err(Error::NotReady)
    );
    let handle = c.state().handle;
    completion(&c, c.action(Action::StopRetrying).unwrap()).await;
    assert!(c.state().retry.stopped);
    assert_eq!(c.state().phase, Phase::Failed);
    assert_eq!(c.state().session.as_deref(), Some(session.as_str()));
    completion(&c, c.action(Action::RetryNow).unwrap()).await;
    phase(&c, Phase::Ready).await;
    assert_eq!(c.state().handle, handle);
    assert_eq!(c.state().retry.attempt, 0);
    assert!(!c.state().retry.stopped);
    assert_eq!(c.action(Action::StopRetrying), Err(Error::NotReady));
    assert!(c.state().generation.connection > generation);
    assert_eq!(c.state().session.as_deref(), Some(session.as_str()));
    assert_eq!(inspector.execute(&pid_command).await.unwrap().1, pid);
    // A subsequent outage still gets automatic recovery, with a fresh budget.
    for bridge in bridges.lock().unwrap().drain(..) {
        bridge.abort();
    }
    phase(&c, Phase::Reconnecting).await;
    // The first automatic retry starts immediately, so it may already be in flight.
    assert!(c.state().retry.attempt <= 1);
    assert!(!c.state().retry.stopped);
    phase(&c, Phase::Ready).await;
    assert_eq!(c.state().retry.attempt, 0);
    assert_eq!(c.state().handle, handle);
    assert_eq!(inspector.execute(&pid_command).await.unwrap().1, pid);
    assert_eq!(
        c.input(target, b"old target".to_vec()),
        Err(Error::StaleGeneration)
    );
    // Stop acknowledging an actual SSH output stream, then close at the queue bound.
    drain.abort();
    let _ = drain.await;
    c.input(c.target().unwrap(), b"i=0; while [ $i -lt 12000 ]; do printf 'SLOW_CONSUMER_0123456789012345678901234567890123456789\\n'; i=$((i+1)); done\r".to_vec()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let (bytes, events) = c.output().metrics();
            if bytes == dgl_core::flow::MAX_OUTPUT || events == dgl_core::flow::MAX_EVENTS {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    c.close();
    tokio::time::timeout(Duration::from_secs(3), c.join())
        .await
        .unwrap();
    proxy.abort();
    for bridge in bridges.lock().unwrap().drain(..) {
        bridge.abort();
    }
    assert_eq!(c.output().metrics(), (0, 0));
    assert_eq!(inspector.execute(&pid_command).await.unwrap().1, pid);
    let mut restored = host;
    restored.last_session = Some(session.clone());
    restored.last_pane = Some(pane);
    // Repeated handles and an independent simultaneous connection do not own the remote PID.
    for _ in 0..3 {
        let first = Connection::start(
            restored.clone(),
            credential.clone(),
            Some(fingerprint.clone()),
        );
        let second = Connection::start(
            restored.clone(),
            credential.clone(),
            Some(fingerprint.clone()),
        );
        phase(&first, Phase::Ready).await;
        phase(&second, Phase::Ready).await;
        assert_ne!(first.state().handle, second.state().handle);
        first.close();
        first.join().await;
        assert_eq!(second.state().phase, Phase::Ready);
        second.close();
        second.join().await;
        assert_eq!(inspector.execute(&pid_command).await.unwrap().1, pid);
    }
    let c = Connection::start(restored, credential, Some(fingerprint));
    phase(&c, Phase::Ready).await;
    assert_eq!(inspector.execute(&pid_command).await.unwrap().1, pid);
    let (_, _) = inspector
        .execute_tmux(
            &dgl_core::command::Command::new(&Operation::KillSession {
                target: session.clone(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    phase(&c, Phase::MissingSession).await;
    assert!(c.state().remote.sessions.iter().all(|s| s.id != session));
    assert!(c.target().is_none());
    completion(
        &c,
        c.action(Action::Manage {
            operation: Operation::NewSession {
                name: "chosen replacement".into(),
            },
        })
        .unwrap(),
    )
    .await;
    assert_eq!(
        c.state().phase,
        Phase::MissingSession,
        "new sessions are never selected automatically"
    );
    let replacement = c
        .state()
        .remote
        .sessions
        .iter()
        .find(|s| s.name == "chosen replacement")
        .unwrap()
        .id
        .clone();
    completion(
        &c,
        c.action(Action::SelectSession { id: replacement }).unwrap(),
    )
    .await;
    phase(&c, Phase::Ready).await;
    c.close();
    c.join().await;
    inspector.close().await;
}

#[tokio::test]
#[ignore = "requires scripts/integration.py disposable OpenSSH/tmux"]
async fn workspace_focus_tree_and_independent_connections() {
    use dgl_core::{command::Command, flow::OutputKind};
    let (host, credential, fingerprint) = fixture("DGL_TEST_KEY_FILE");
    let mut inspector = ssh::connect(
        &host,
        &credential,
        Some(fingerprint.clone()),
        Arc::new(Mutex::new(None)),
    )
    .await
    .unwrap();
    assert!(inspector.discover().await.unwrap());
    let c = Connection::start(host.clone(), credential.clone(), Some(fingerprint.clone()));
    phase(&c, Phase::Selecting).await;
    for name in ["ux-first", "ux-other"] {
        completion(
            &c,
            c.action(Action::Manage {
                operation: Operation::NewSession { name: name.into() },
            })
            .unwrap(),
        )
        .await;
    }
    // Initial navigation already contains windows/panes for every session.
    let remote = c.state().remote.clone();
    let first = remote
        .sessions
        .iter()
        .find(|s| s.name == "ux-first")
        .unwrap()
        .id
        .clone();
    let other = remote
        .sessions
        .iter()
        .find(|s| s.name == "ux-other")
        .unwrap()
        .id
        .clone();
    let first_window = remote
        .windows
        .iter()
        .find(|w| w.session == first)
        .unwrap()
        .id
        .clone();
    let left = remote
        .panes
        .iter()
        .find(|p| p.window == first_window)
        .unwrap()
        .id
        .clone();
    let other_window = remote
        .windows
        .iter()
        .find(|w| w.session == other)
        .unwrap()
        .id
        .clone();
    let other_pane = remote
        .panes
        .iter()
        .find(|p| p.window == other_window)
        .unwrap()
        .id
        .clone();
    let (events, drain) = drain(&c);
    completion(
        &c,
        c.action(Action::SelectTarget {
            session: first.clone(),
            window: Some(first_window.clone()),
            pane: Some(left.clone()),
        })
        .unwrap(),
    )
    .await;
    let mut second_host = host;
    second_host.last_session = Some(first.clone());
    second_host.last_pane = Some(left.clone());
    let second = Connection::start(second_host, credential, Some(fingerprint));
    phase(&second, Phase::Ready).await;
    assert_ne!(c.state().handle, second.state().handle);
    completion(
        &c,
        c.action(Action::Manage {
            operation: Operation::Split {
                target: left.clone(),
                horizontal: true,
            },
        })
        .unwrap(),
    )
    .await;
    let right = c.state().pane.clone().unwrap();
    assert_ne!(right, left);
    for (direction, expected) in [('L', left.clone()), ('R', right.clone())] {
        let previous = c.target().unwrap();
        completion(
            &c,
            c.action(Action::Manage {
                operation: Operation::FocusPane {
                    target: previous.pane_id.clone(),
                    direction,
                },
            })
            .unwrap(),
        )
        .await;
        assert_eq!(c.target().unwrap().pane_id, expected);
        assert_eq!(
            c.input(previous, b"stale".to_vec()),
            Err(Error::StaleGeneration)
        );
    }
    completion(
        &c,
        c.action(Action::Manage {
            operation: Operation::Split {
                target: right.clone(),
                horizontal: false,
            },
        })
        .unwrap(),
    )
    .await;
    let bottom = c.state().pane.clone().unwrap();
    assert_ne!(bottom, right);
    for (direction, expected) in [
        ('U', right.clone()),
        ('D', bottom.clone()),
        ('L', left.clone()),
        ('R', bottom.clone()),
    ] {
        let source = c.target().unwrap().pane_id;
        completion(
            &c,
            c.action(Action::Manage {
                operation: Operation::FocusPane {
                    target: source,
                    direction,
                },
            })
            .unwrap(),
        )
        .await;
        // Right from a tall pane may choose either right-hand neighbor; ask tmux for its authoritative active pane.
        let state = c.state();
        let actual = state
            .remote
            .panes
            .iter()
            .find(|p| p.window == first_window && p.active)
            .unwrap()
            .id
            .clone();
        if direction != 'R' {
            assert_eq!(actual, expected);
        }
        assert_eq!(c.target().unwrap().pane_id, actual);
        let marker = format!("UX_FOCUS_{direction}");
        completion(
            &c,
            c.input(
                c.target().unwrap(),
                format!("printf '{marker}\\n'\r").into_bytes(),
            )
            .unwrap(),
        )
        .await;
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let (_, bytes) = inspector
                    .execute_tmux(
                        &Command::new(&Operation::Capture {
                            target: actual.clone(),
                        })
                        .unwrap(),
                    )
                    .await
                    .unwrap();
                if String::from_utf8_lossy(&bytes).contains(&marker) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while second.state().pane.as_ref() != Some(&actual) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
    completion(
        &c,
        c.action(Action::SelectTarget {
            session: other.clone(),
            window: Some(other_window),
            pane: Some(other_pane.clone()),
        })
        .unwrap(),
    )
    .await;
    assert_eq!(c.state().session.as_ref(), Some(&other));
    assert_eq!(c.target().unwrap().pane_id, other_pane);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let before_resize = c.target().unwrap();
    events.lock().unwrap().clear();
    completion(
        &c,
        c.action(Action::Resize {
            columns: 101,
            rows: 37,
        })
        .unwrap(),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let target = c.target().unwrap();
    assert_eq!(target.connection, before_resize.connection);
    assert_eq!(
        target.generation.connection,
        before_resize.generation.connection
    );
    assert_eq!(target.generation.pane, before_resize.generation.pane);
    assert_eq!(target.generation.size, before_resize.generation.size + 1);
    assert!(!c.state().resizing);
    assert_eq!(
        events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.kind == OutputKind::ResetBegin)
            .count(),
        1,
        "one resize must not be captured again for its layout notification"
    );
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.kind == OutputKind::ResetEnd
                && e.target == c.state().render_targets[&target.pane_id])
    );
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.kind == OutputKind::Resize
                && e.target.pane_id == other_pane
                && e.size.columns == 101
                && e.size.rows == 37)
    );
    assert_eq!(second.state().session.as_ref(), Some(&first));
    assert!(
        second
            .state()
            .remote
            .panes
            .iter()
            .any(|p| Some(&p.id) == second.state().pane.as_ref() && p.window == first_window)
    );
    events.lock().unwrap().clear();
    completion(
        &c,
        c.action(Action::Resize {
            columns: 101,
            rows: 37,
        })
        .unwrap(),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        c.target().unwrap(),
        target,
        "identical dimensions keep the output generation"
    );
    assert!(
        !events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e.kind, OutputKind::ResetBegin | OutputKind::Resize))
    );
    // Another client can constrain the actual pane while Android's viewport changes.
    let (mut constrained_host, constrained_credential, constrained_fingerprint) =
        fixture("DGL_TEST_KEY_FILE");
    constrained_host.last_session = Some(other.clone());
    constrained_host.last_pane = Some(other_pane.clone());
    let constrained = Connection::start(
        constrained_host,
        constrained_credential,
        Some(constrained_fingerprint),
    );
    phase(&constrained, Phase::Ready).await;
    let result = std::process::Command::new(std::env::var("DGL_TEST_TMUX_WRAPPER").unwrap())
        .args(["set-option", "-w", "-t", &other, "window-size", "smallest"])
        .output()
        .unwrap();
    assert!(result.status.success());
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let s = c.state();
            if s.phase == Phase::Ready
                && s.remote
                    .panes
                    .iter()
                    .any(|p| p.id == other_pane && p.width == 80 && p.height == 24)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    events.lock().unwrap().clear();
    let constrained_target = c.target().unwrap();
    completion(
        &c,
        c.action(Action::Resize {
            columns: 135,
            rows: 45,
        })
        .unwrap(),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(c.target().unwrap(), constrained_target);
    assert!(
        !events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.kind == OutputKind::ResetBegin)
    );
    assert!(
        events.lock().unwrap().is_empty(),
        "unchanged server grid needs no renderer resize"
    );
    constrained.close();
    constrained.join().await;
    c.close();
    c.join().await;
    second.close();
    second.join().await;
    drain.abort();
    for target in [first, other] {
        inspector
            .execute_tmux(&Command::new(&Operation::KillSession { target }).unwrap())
            .await
            .unwrap();
    }
    inspector.close().await;
}

#[tokio::test]
#[ignore = "requires scripts/integration.py; isolated SSH/tmux metadata subscriptions"]
async fn hierarchy_titles_all_sessions_without_screen_reset() {
    use dgl_core::{connection::State, flow::OutputKind};
    fn tmux(args: &[&str]) -> String {
        let output = std::process::Command::new(std::env::var("DGL_TEST_TMUX_WRAPPER").unwrap())
            .arg("-u")
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }
    async fn until(c: &Connection, predicate: impl Fn(&State) -> bool) {
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let state = c.state();
                assert!(
                    !matches!(state.phase, Phase::Failed | Phase::Closed),
                    "{state:?}"
                );
                if predicate(&state) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("metadata timeout: {:?}", c.state()));
    }
    fn title(pane: &str, value: &str) {
        tmux(&["select-pane", "-t", pane, "-T", &value.replace('#', "##")]);
    }
    let root = std::path::PathBuf::from(std::env::var("DGL_TEST_ROOT").unwrap());
    let long = "구분하세요 tmux session 🚀 | ' \\ #{pane_id} ".repeat(8);
    let script = root.join("hierarchy-input.sh");
    let received = root.join("hierarchy-input.txt");
    std::fs::write(
        &script,
        format!(
            "printf '\\033]2;%s\\007' {}\nstty -echo\nwhile IFS= read -r line; do case \"$line\" in title:*) printf '\\033]2;%s\\007' \"${{line#title:}}\";; *) printf '%s\\n' \"$line\" >> {};; esac; done\n",
            dgl_core::command::quote(&long).unwrap(),
            dgl_core::command::quote(received.to_str().unwrap()).unwrap()
        ),
    )
    .unwrap();
    let command = format!(
        "/bin/sh {}",
        dgl_core::command::quote(script.to_str().unwrap()).unwrap()
    );
    let ids = tmux(&[
        "new-session",
        "-d",
        "-s",
        "hierarchy-a",
        "-x",
        "100",
        "-y",
        "30",
        "-P",
        "-F",
        "#{session_id}|#{window_id}|#{pane_id}",
        &command,
    ]);
    let ids: Vec<_> = ids.split('|').collect();
    let (session, window, pane) = (ids[0], ids[1], ids[2]);
    let sibling = tmux(&[
        "split-window",
        "-h",
        "-d",
        "-t",
        pane,
        "-P",
        "-F",
        "#{pane_id}",
        "sleep 120",
    ]);
    let hidden = tmux(&[
        "new-window",
        "-d",
        "-t",
        session,
        "-n",
        "hidden",
        "-P",
        "-F",
        "#{window_id}|#{pane_id}",
        "sleep 120",
    ]);
    let hidden: Vec<_> = hidden.split('|').collect();
    let other = tmux(&[
        "new-session",
        "-d",
        "-s",
        "hierarchy-b",
        "-P",
        "-F",
        "#{session_id}|#{window_id}|#{pane_id}",
        "sleep 120",
    ]);
    let other: Vec<_> = other.split('|').collect();
    let other_hidden = tmux(&[
        "new-window",
        "-d",
        "-t",
        other[0],
        "-P",
        "-F",
        "#{pane_id}",
        "sleep 120",
    ]);

    title(&sibling, "다른 패널");
    title(hidden[1], "숨겨진 창");
    title(other[2], "다른 세션");
    title(&other_hidden, "다른 세션의 숨겨진 창");
    let (host, credential, fingerprint) = fixture("DGL_TEST_KEY_FILE");
    let c = Connection::start(host.clone(), credential.clone(), Some(fingerprint.clone()));
    let sub = c.output().subscribe().unwrap();
    phase(&c, Phase::Selecting).await;
    assert_eq!(
        c.state()
            .remote
            .panes
            .iter()
            .find(|p| p.id == pane)
            .unwrap()
            .title
            .trim_end(),
        // tmux 3.7 sanitizes stored titles (including backslashes); preserve
        // exactly the server's pane_title rather than undoing its own rules.
        tmux(&["display-message", "-p", "-t", pane, "#{pane_title}"])
    );
    completion(
        &c,
        c.action(Action::SelectTarget {
            session: session.into(),
            window: Some(window.into()),
            pane: Some(pane.into()),
        })
        .unwrap(),
    )
    .await;
    phase(&c, Phase::Ready).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let target = c.target().unwrap();
    let pid = tmux(&["display-message", "-p", "-t", pane, "#{pane_pid}"]);
    while let Some(event) = c.output().poll(sub).unwrap() {
        c.output().ack(sub, event.sequence).unwrap();
    }
    completion(
        &c,
        c.input(target.clone(), b"exactly-once\r".to_vec()).unwrap(),
    )
    .await;
    // Isolate the OSC path from the existing one-second metadata subscription.
    // Older tmux is polled instead and must never be given a subscription; the
    // poll cannot be paused there, so only subscribing servers check the gating.
    let subscribed = dgl_core::command::safe_subscriptions(&format!(
        "tmux {}",
        std::env::var("DGL_TEST_TMUX_VERSION").unwrap()
    ));
    let client = tmux(&["list-clients", "-t", session, "-F", "#{client_name}"]);
    assert_eq!(client.lines().count(), 1);
    if subscribed {
        tmux(&["refresh-client", "-t", &client, "-B", "dgl-metadata"]);
    }
    tmux(&["set-window-option", "-t", window, "automatic-rename", "off"]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    c.set_title_updates_enabled(true);
    for value in ["빠른 제목 🚀 | ' #{}", "마지막 제목", ""] {
        tmux(&["send-keys", "-t", pane, "-l", &format!("title:{value}")]);
        tmux(&["send-keys", "-t", pane, "Enter"]);
        until(&c, |s| {
            s.remote
                .panes
                .iter()
                .any(|p| p.id == pane && p.title == value)
        })
        .await;
        assert_eq!(c.target().unwrap(), target);
        assert_eq!(c.state().phase, Phase::Ready);
    }
    c.set_title_updates_enabled(false);
    tmux(&[
        "send-keys",
        "-t",
        pane,
        "-l",
        "title:hidden fast path disabled",
    ]);
    tmux(&["send-keys", "-t", pane, "Enter"]);
    let pane_title = |c: &Connection| {
        c.state()
            .remote
            .panes
            .iter()
            .find(|p| p.id == pane)
            .unwrap()
            .title
            .clone()
    };
    tokio::time::sleep(Duration::from_millis(650)).await;
    assert!(!subscribed || pane_title(&c).is_empty());
    c.set_title_updates_enabled(true);
    tokio::time::sleep(Duration::from_millis(550)).await;
    assert!(
        !subscribed || pane_title(&c).is_empty(),
        "returning alone must not poll"
    );
    tmux(&["send-keys", "-t", pane, "-l", "title:foreground again"]);
    tmux(&["send-keys", "-t", pane, "Enter"]);
    until(&c, |s| {
        s.remote
            .panes
            .iter()
            .any(|p| p.id == pane && p.title == "foreground again")
    })
    .await;
    let mut live = Vec::new();
    while let Some(event) = c.output().poll(sub).unwrap() {
        assert_ne!(
            event.kind,
            OutputKind::ResetBegin,
            "title queries must preserve the screen"
        );
        if event.kind == OutputKind::Live {
            live.extend_from_slice(&event.bytes);
        }
        c.output().ack(sub, event.sequence).unwrap();
    }
    assert!(
        live.windows(b"\x1b]2;foreground again\x07".len())
            .any(|w| w == b"\x1b]2;foreground again\x07"),
        "OSC output must be delivered verbatim"
    );
    c.set_title_updates_enabled(false);
    let subscription = dgl_core::command::Command::new(&Operation::MetadataSubscription)
        .unwrap()
        .wire;
    let format = subscription
        .strip_prefix("refresh-client -B '")
        .unwrap()
        .strip_suffix('\'')
        .unwrap();
    if subscribed {
        tmux(&["refresh-client", "-t", &client, "-B", format]);
    }
    // A running program changes the OSC title without a tmux rename command.
    // The format subscription must update metadata without changing the input target.
    tmux(&["send-keys", "-t", pane, "-l", "title:OSC live title 🚀"]);
    tmux(&["send-keys", "-t", pane, "Enter"]);
    until(&c, |s| {
        s.remote
            .panes
            .iter()
            .any(|p| p.id == pane && p.title == "OSC live title 🚀")
    })
    .await;
    assert_eq!(c.target().unwrap(), target);
    title(pane, "제목 변경 🚀 | ' #(");
    until(&c, |s| {
        s.remote
            .panes
            .iter()
            .any(|p| p.id == pane && p.title == "제목 변경 🚀 | ' #(")
    })
    .await;
    title(hidden[1], "숨긴 창 변경");
    title(&other_hidden, "다른 세션 변경");
    until(&c, |s| {
        s.remote
            .panes
            .iter()
            .any(|p| p.id == hidden[1] && p.title == "숨긴 창 변경")
            && s.remote
                .panes
                .iter()
                .any(|p| p.id == other_hidden && p.title == "다른 세션 변경")
    })
    .await;
    tmux(&["select-pane", "-t", &sibling]);
    until(&c, |s| {
        s.remote
            .panes
            .iter()
            .any(|p| p.id == sibling && p.active && p.title == "다른 패널")
    })
    .await;
    completion(
        &c,
        c.action(Action::Manage {
            operation: Operation::RenameSession {
                target: session.into(),
                name: "renamed-session".into(),
            },
        })
        .unwrap(),
    )
    .await;
    completion(
        &c,
        c.action(Action::Manage {
            operation: Operation::RenameWindow {
                target: window.into(),
                name: "renamed-window".into(),
            },
        })
        .unwrap(),
    )
    .await;
    completion(
        &c,
        c.action(Action::Manage {
            operation: Operation::RenamePane {
                target: pane.into(),
                name: "패널 제목 변경 #S".into(),
            },
        })
        .unwrap(),
    )
    .await;
    until(&c, |s| {
        s.remote
            .panes
            .iter()
            .any(|p| p.id == pane && p.title == "패널 제목 변경 #S")
    })
    .await;
    tmux(&[
        "move-window",
        "-d",
        "-s",
        hidden[0],
        "-t",
        "renamed-session:9",
    ]);
    until(&c, |s| {
        s.remote
            .windows
            .iter()
            .any(|w| w.id == hidden[0] && w.index == 9)
    })
    .await;
    title(&sibling, "");
    until(&c, |s| {
        s.remote
            .panes
            .iter()
            .any(|p| p.id == sibling && p.title.is_empty())
            && s.remote
                .windows
                .iter()
                .any(|w| w.id == window && w.name == "renamed-window")
    })
    .await;
    // Process changes are observed even when neither title nor window name changes.
    tmux(&["respawn-pane", "-k", "-t", &other_hidden, "cat"]);
    until(&c, |s| {
        s.remote
            .panes
            .iter()
            .any(|p| p.id == other_hidden && p.command == "cat")
    })
    .await;
    completion(&c, c.action(Action::Refresh).unwrap()).await;
    assert_eq!(c.target().unwrap().pane_id, sibling);
    assert_eq!(c.state().render_targets.len(), 2);
    assert_eq!(c.state().phase, Phase::Ready);
    while let Some(event) = c.output().poll(sub).unwrap() {
        assert_eq!(
            event.kind,
            OutputKind::Live,
            "metadata caused terminal reset"
        );
        c.output().ack(sub, event.sequence).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&received).unwrap(),
        "exactly-once\n"
    );
    let snapshot = c.state();
    c.close();
    c.join().await;
    title(pane, "재접속 제목");
    let mut reconnect_host = host;
    reconnect_host.last_session = Some(session.into());
    reconnect_host.last_pane = Some(pane.into());
    let c = Connection::start(reconnect_host, credential, Some(fingerprint));
    let sub = c.output().subscribe().unwrap();
    phase(&c, Phase::Ready).await;
    assert_eq!(c.target().unwrap().pane_id, sibling);
    assert_eq!(
        tmux(&["display-message", "-p", "-t", pane, "#{pane_pid}"]),
        pid
    );
    assert_eq!(
        c.state()
            .remote
            .panes
            .iter()
            .find(|p| p.id == pane)
            .unwrap()
            .title,
        "재접속 제목"
    );
    assert_eq!(
        c.state().remote.windows.len(),
        snapshot.remote.windows.len()
    );
    title(pane, "재접속 후 변경");
    until(&c, |s| {
        s.remote
            .panes
            .iter()
            .any(|p| p.id == pane && p.title == "재접속 후 변경")
    })
    .await;
    while let Some(event) = c.output().poll(sub).unwrap() {
        c.output().ack(sub, event.sequence).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&received).unwrap(),
        "exactly-once\n"
    );
    // A hidden/background renderer has no output consumer. Title events still
    // reach the metadata listener for every session and window.
    c.output().unsubscribe(sub);
    let before = c.target().unwrap();
    tmux(&["send-keys", "-t", pane, "-l", "title:OSC while hidden"]);
    tmux(&["send-keys", "-t", pane, "Enter"]);
    until(&c, |s| {
        s.remote
            .panes
            .iter()
            .any(|p| p.id == pane && p.title == "OSC while hidden")
    })
    .await;
    assert_eq!(c.target().unwrap(), before);
    c.close();
    c.join().await;
    tmux(&["kill-session", "-t", session]);
    tmux(&["kill-session", "-t", other[0]]);
}

#[path = "ssh_integration/window_sync.rs"]
mod window_sync;

#[path = "ssh_integration/resume.rs"]
mod resume;

#[tokio::test]
#[ignore = "requires scripts/integration.py disposable OpenSSH/tmux"]
async fn last_focused_client_takes_the_window_size() {
    use dgl_core::connection::State;
    async fn until(c: &Connection, what: &str, f: impl Fn(&State) -> bool) {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let s = c.state();
                if s.phase == Phase::Ready && f(&s) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{what}: {:?}", c.state()));
    }
    /// Ends the transport of the session's client that is `width` columns wide, as a
    /// network loss would, and waits for the connection's automatic reattach.
    async fn reconnect(c: &Connection, session: &str, width: u16) {
        let clients = std::process::Command::new(std::env::var("DGL_TEST_TMUX_WRAPPER").unwrap())
            .args([
                "list-clients",
                "-t",
                session,
                "-F",
                "#{client_pid} #{client_width}",
            ])
            .output()
            .unwrap();
        let clients = String::from_utf8(clients.stdout).unwrap();
        let client = clients
            .lines()
            .find(|l| l.ends_with(&format!(" {width}")))
            .and_then(|l| l.split_whitespace().next())
            .unwrap_or_else(|| panic!("client {width}: {clients}"))
            .to_owned();
        let parent = std::process::Command::new("ps")
            .args(["-o", "ppid=", "-p", &client])
            .output()
            .unwrap();
        let parent = String::from_utf8(parent.stdout).unwrap().trim().to_owned();
        let connection = c.state().generation.connection;
        assert!(
            std::process::Command::new("kill")
                .arg(&parent)
                .status()
                .unwrap()
                .success()
        );
        tokio::time::timeout(Duration::from_secs(20), async {
            while c.state().generation.connection == connection {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the transport ends");
        phase(c, Phase::Ready).await;
    }
    fn window(s: &State) -> (u16, u16) {
        let w = s
            .remote
            .windows
            .iter()
            .find(|w| Some(&w.id) == s.window.as_ref())
            .unwrap();
        (w.width, w.height)
    }
    let (host, credential, fingerprint) = fixture("DGL_TEST_KEY_FILE");
    let desktop = Connection::start(host.clone(), credential.clone(), Some(fingerprint.clone()));
    phase(&desktop, Phase::Selecting).await;
    completion(
        &desktop,
        desktop
            .action(Action::Manage {
                operation: Operation::NewSession {
                    name: "size-claim".into(),
                },
            })
            .unwrap(),
    )
    .await;
    let session = desktop
        .state()
        .remote
        .sessions
        .iter()
        .find(|s| s.name == "size-claim")
        .unwrap()
        .id
        .clone();
    completion(
        &desktop,
        desktop
            .action(Action::SelectSession {
                id: session.clone(),
            })
            .unwrap(),
    )
    .await;
    completion(
        &desktop,
        desktop
            .action(Action::Resize {
                columns: 120,
                rows: 40,
            })
            .unwrap(),
    )
    .await;
    until(&desktop, "desktop size", |s| window(s) == (120, 40)).await;
    // Claims need an attached tmux client.
    let (mut mobile_host, mobile_credential, mobile_fingerprint) = fixture("DGL_TEST_KEY_FILE");
    mobile_host.last_session = Some(session.clone());
    let mobile = Connection::start(mobile_host, mobile_credential, Some(mobile_fingerprint));
    assert_eq!(
        mobile.action(Action::ClaimSize { force: true }),
        Err(Error::NotReady)
    );
    phase(&mobile, Phase::Ready).await;
    completion(
        &mobile,
        mobile
            .action(Action::Resize {
                columns: 70,
                rows: 20,
            })
            .unwrap(),
    )
    .await;
    // The client that attached last owns the window; the other one notices the takeover.
    until(&mobile, "mobile size", |s| {
        window(s) == (70, 20) && !s.displaced
    })
    .await;
    until(&desktop, "desktop displaced", |s| {
        window(s) == (70, 20) && s.displaced
    })
    .await;
    // Unforced claims (before user input) only act after a takeover.
    completion(
        &mobile,
        mobile.action(Action::ClaimSize { force: false }).unwrap(),
    )
    .await;
    assert_eq!(window(&mobile.state()), (70, 20));
    // Hook output reaches control clients as blocks DGL did not ask for.
    let hook = std::process::Command::new(std::env::var("DGL_TEST_TMUX_WRAPPER").unwrap())
        .args([
            "set-hook",
            "-t",
            &session,
            "after-select-window",
            "display-message -p hooked",
        ])
        .output()
        .unwrap();
    assert!(hook.status.success());
    let target = desktop.target().unwrap();
    completion(
        &desktop,
        desktop.action(Action::ClaimSize { force: false }).unwrap(),
    )
    .await;
    // The claim's resize is applied and captured in its own round trip.
    let s = desktop.state();
    assert_eq!(window(&s), (120, 40));
    assert!(!s.displaced && s.accepts_input(), "{s:?}");
    assert!(
        desktop.target().unwrap().same_input_destination(&target),
        "a claim keeps the input destination"
    );
    until(&mobile, "mobile displaced", |s| {
        window(s) == (120, 40) && s.displaced
    })
    .await;
    // A focus gain claims even without an observed takeover, and the window follows.
    completion(
        &mobile,
        mobile.action(Action::ClaimSize { force: true }).unwrap(),
    )
    .await;
    until(&desktop, "mobile focus", |s| {
        window(s) == (70, 20) && s.displaced
    })
    .await;
    completion(
        &desktop,
        desktop.action(Action::ClaimSize { force: true }).unwrap(),
    )
    .await;
    until(&mobile, "desktop focus", |s| {
        window(s) == (120, 40) && s.displaced
    })
    .await;
    // An automatic reconnect does not take the window from the client in use.
    completion(
        &mobile,
        mobile.action(Action::ClaimSize { force: true }).unwrap(),
    )
    .await;
    until(&desktop, "mobile in use", |s| {
        window(s) == (70, 20) && s.displaced
    })
    .await;
    reconnect(&desktop, &session, 120).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(window(&mobile.state()), (70, 20));
    let s = desktop.state();
    assert_eq!(window(&s), (70, 20));
    assert!(s.displaced, "the reattached client knows it is displaced");
    completion(
        &desktop,
        desktop.action(Action::ClaimSize { force: false }).unwrap(),
    )
    .await;
    assert_eq!(window(&desktop.state()), (120, 40));
    until(&mobile, "reattached claim", |s| {
        window(s) == (120, 40) && s.displaced
    })
    .await;
    // A policy other than `latest` keeps its size: one claim, then input does not claim again.
    let result = std::process::Command::new(std::env::var("DGL_TEST_TMUX_WRAPPER").unwrap())
        .args([
            "set-option",
            "-w",
            "-t",
            &session,
            "window-size",
            "smallest",
        ])
        .output()
        .unwrap();
    assert!(result.status.success());
    until(&desktop, "smallest policy", |s| {
        window(s) == (70, 20) && s.displaced
    })
    .await;
    completion(
        &desktop,
        desktop.action(Action::ClaimSize { force: false }).unwrap(),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let s = desktop.state();
    assert_eq!(window(&s), (70, 20));
    assert!(!s.displaced, "an ineffective claim is not repeated");
    // A reattached client that nobody took the window from resizes it, although an
    // unflagged client is attached elsewhere on the server.
    completion(
        &mobile,
        mobile
            .action(Action::Manage {
                operation: Operation::NewSession {
                    name: "size-claim-other".into(),
                },
            })
            .unwrap(),
    )
    .await;
    let other = mobile
        .state()
        .remote
        .sessions
        .iter()
        .find(|s| s.name == "size-claim-other")
        .unwrap()
        .id
        .clone();
    completion(
        &mobile,
        mobile
            .action(Action::SelectSession { id: other.clone() })
            .unwrap(),
    )
    .await;
    until(&desktop, "desktop alone", |s| window(s) == (120, 40)).await;
    reconnect(&desktop, &session, 120).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!desktop.state().displaced);
    completion(
        &desktop,
        desktop
            .action(Action::Resize {
                columns: 100,
                rows: 30,
            })
            .unwrap(),
    )
    .await;
    assert_eq!(window(&desktop.state()), (100, 30));
    for c in [desktop, mobile] {
        c.close();
        c.join().await;
    }
    let mut inspector = ssh::connect(
        &host,
        &credential,
        Some(fingerprint),
        Arc::new(Mutex::new(None)),
    )
    .await
    .unwrap();
    assert!(inspector.discover().await.unwrap());
    for target in [session, other] {
        inspector
            .execute_tmux(
                &dgl_core::command::Command::new(&Operation::KillSession { target }).unwrap(),
            )
            .await
            .unwrap();
    }
    inspector.close().await;
}

/// Full tmux-path lookup and SFTP v3 streaming against the isolated OpenSSH fixture.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires scripts/integration.py"]
async fn sftp_session_folder_and_streaming_round_trip() {
    use dgl_core::sftp::{Browser, CopyRequest, LocalPaths, Transfer};
    use std::path::PathBuf;
    let (host, credential, key) = fixture("DGL_TEST_KEY_FILE");
    let root = PathBuf::from(std::env::var("DGL_TEST_ROOT").unwrap())
        .canonicalize()
        .unwrap();
    let remote = root.join("sftp work");
    let source = root.join("source").join("data.bin");
    let empty = remote.join("empty");
    let download = root.join("downloads");
    for dir in [&empty, source.parent().unwrap(), download.as_path()] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let data = (0..180_001).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    std::fs::write(&source, &data).unwrap();
    let output = std::process::Command::new(std::env::var("DGL_TEST_TMUX_WRAPPER").unwrap())
        .args([
            "new-session",
            "-dP",
            "-F",
            "#{session_id} #{pane_id}",
            "-s",
            "sftp-fixture",
            "-c",
        ])
        .arg(&remote)
        .output()
        .unwrap();
    assert!(output.status.success());
    let ids = std::str::from_utf8(&output.stdout)
        .unwrap()
        .trim()
        .split_once(' ')
        .unwrap();
    let files = Arc::new(Browser::new(
        host.clone(),
        credential.clone(),
        Some(key.clone()),
        Some(ids.0.into()),
        Some(ids.1.into()),
    ));
    let listing = files.browse(None).await.unwrap();
    assert_eq!(listing.path, remote.to_str().unwrap());
    assert_eq!(listing.fallback, None);
    assert!(
        listing
            .entries
            .iter()
            .any(|e| e.directory && e.name == "empty")
    );
    assert!(
        files
            .browse(empty.to_str())
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    let note = remote.join("한 글.md");
    std::fs::write(&note, "# Preview\n").unwrap();
    let reference = dgl_core::sftp::PreviewFile::parse("./한 글.md:1").unwrap();
    let preview = files.preview(&reference).await.unwrap();
    assert_eq!(preview.path, note.to_str().unwrap());
    assert_eq!(preview.bytes, b"# Preview\n");
    let absolute = dgl_core::sftp::PreviewFile::parse(note.to_str().unwrap()).unwrap();
    assert_eq!(files.preview(&absolute).await.unwrap().bytes, preview.bytes);
    let stale = Browser::new(
        host.clone(),
        credential.clone(),
        Some(key.clone()),
        Some(ids.0.into()),
        Some("%9999999".into()),
    );
    assert!(stale.preview(&reference).await.is_err());
    std::fs::remove_file(note).unwrap();
    let default = Browser::new(host, credential, Some(key), None, None)
        .browse(None)
        .await
        .unwrap();
    assert!(default.fallback.is_none());
    let upload = CopyRequest {
        upload: true,
        sources: vec![source.display().to_string()],
        destination: listing.path.clone(),
        name: None,
    };
    async fn wait(job: &Transfer, conflict: bool) {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let p = job.progress();
                if p.done {
                    assert!(!conflict, "unexpected completion {p:?}");
                    break;
                }
                if conflict && p.conflict.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
    let send = files.start(Arc::new(LocalPaths), upload.clone());
    // Navigation cannot retarget the enqueued copy.
    files.browse(Some(&default.path)).await.unwrap();
    wait(&send, false).await;
    assert_eq!(send.progress().error, None);
    let fetch = CopyRequest {
        upload: false,
        sources: vec![remote.join("data.bin").display().to_string()],
        destination: download.display().to_string(),
        name: None,
    };
    let mixed = files.start(
        Arc::new(LocalPaths),
        CopyRequest {
            sources: vec![fetch.sources[0].clone(), empty.display().to_string()],
            ..fetch.clone()
        },
    );
    wait(&mixed, false).await;
    assert_eq!(mixed.progress().completed, 0);
    assert!(
        mixed
            .progress()
            .error
            .unwrap()
            .contains("Unsupported source")
    );
    assert_eq!(std::fs::read_dir(&download).unwrap().count(), 0);
    let stale = files.start_open(fetch.clone(), data.len() as u64 - 1);
    wait(&stale, false).await;
    assert!(stale.progress().error.is_some());
    assert_eq!(std::fs::read_dir(&download).unwrap().count(), 0);
    let get = files.start_open(fetch.clone(), data.len() as u64);
    wait(&get, false).await;
    assert_eq!(get.progress().error, None);
    assert_eq!(std::fs::read(download.join("data.bin")).unwrap(), data);
    std::fs::write(&source, b"replacement").unwrap();
    let cancelled = files.start(Arc::new(LocalPaths), upload.clone());
    wait(&cancelled, true).await;
    cancelled.cancel();
    wait(&cancelled, false).await;
    assert_eq!(cancelled.progress().error.as_deref(), Some("Cancelled"));
    assert_eq!(std::fs::read(remote.join("data.bin")).unwrap(), data);
    for req in [upload, fetch] {
        let job = files.start(Arc::new(LocalPaths), req);
        wait(&job, true).await;
        let conflict = job.progress().conflict.unwrap();
        job.overwrite("unrelated file");
        assert_eq!(job.progress().conflict.as_deref(), Some(conflict.as_str()));
        job.overwrite(&conflict);
        wait(&job, false).await;
        assert_eq!(job.progress().error, None);
    }
    assert_eq!(
        std::fs::read(download.join("data.bin")).unwrap(),
        b"replacement"
    );
    let cleanup = std::process::Command::new(std::env::var("DGL_TEST_TMUX_WRAPPER").unwrap())
        .args(["kill-session", "-t", ids.0])
        .status()
        .unwrap();
    assert!(cleanup.success());
}
