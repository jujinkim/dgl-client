//! Exercise protocol boundaries with in-memory peers. No CLI, credentials or network.
use super::*;
use std::{cell::RefCell, collections::VecDeque, rc::Rc};
mod fast;

#[derive(Default, Clone)]
struct Mock {
    input: Rc<RefCell<VecDeque<Value>>>,
    output: Rc<RefCell<Vec<Value>>>,
    proof: Rc<RefCell<Option<&'static str>>>,
}
impl Mock {
    fn connect(&self, agent: &'static str) -> Session {
        self.connect_in(agent, Mode::Ask)
    }
    fn connect_in(&self, agent: &'static str, mode: Mode) -> Session {
        let opts = Options {
            session: "thread".into(),
            mode,
            ..Default::default()
        };
        let mut s = Session::connected(agent, Path::new("."), opts, Box::new(self.clone()));
        s.started = true;
        s
    }
    fn codex(&self) -> Result<Session> {
        let mut s = self.connect("Codex");
        self.input
            .borrow_mut()
            .push_back(json!({"id":1,"result":{"turn":{"id":"turn"}}}));
        s.codex_submit("fixture", &mut ())?;
        self.output.borrow_mut().clear();
        Ok(s)
    }
}
impl Peer for Mock {
    fn take(&self) -> Result<Option<Value>> {
        self.input
            .borrow_mut()
            .pop_front()
            .map(Some)
            .ok_or(Problem("interrupted"))
    }
    fn check_open(&mut self) -> Result<()> {
        Ok(())
    }
    fn consume(&self, agent: &str) -> Result<bool> {
        if *self.proof.borrow() == Some(agent) {
            self.proof.borrow_mut().take();
            return Ok(true);
        }
        Ok(false)
    }
    fn send(&mut self, m: &Value) -> Result<()> {
        self.output.borrow_mut().push(m.clone());
        Ok(())
    }
}
#[derive(Default)]
struct Cards(Vec<Value>);
impl Sink for Cards {
    fn ask(&mut self, request: Inquiry<'_>, open: &mut dyn FnMut() -> Result<()>) -> Result<Value> {
        open()?;
        Ok(match request {
            Inquiry::Permission(details) => {
                self.0.push(details.clone());
                json!(true)
            }
            Inquiry::Question(form) => {
                self.0.push(json!(form));
                json!("yes")
            }
        })
    }
}

fn scope() -> Value {
    json!({"threadId":"thread","turnId":"turn","itemId":"item"})
}

#[test]
fn a_reply_about_limits_shows_a_live_cli_but_never_a_live_turn() -> Result<()> {
    #[derive(Default)]
    struct Pulses(Vec<Pulse>);
    impl Sink for Pulses {
        fn pulse(&mut self, sign: Pulse) {
            self.0.push(sign);
        }
    }
    let usage = json!({"rate_limits":{"limits":[{"group":"session","percent":39,
        "resets_at":"2030-01-01T00:00:00+00:00"}]}});
    assert!(!quota::claude(&usage).list().is_empty());
    for (reply, sign) in [(usage, Pulse::Replied), (json!({}), Pulse::Unsupported)] {
        let mock = Mock::default();
        let mut client = mock.connect("Claude");
        client.next_reading = Some(Instant::now());
        let mut pulses = Pulses::default();
        mock.input
            .borrow_mut()
            .push_back(json!({"type":"tool_progress"}));
        client.receive(&mut pulses)?;
        assert_eq!(pulses.0, [Pulse::Asked]);
        let key = client.reading.clone().unwrap();
        mock.input.borrow_mut().extend([
            json!({"type":"control_response","response":{"request_id":key,"response":reply}}),
            json!({"type":"stream_event"}),
        ]);
        client.receive(&mut pulses)?;
        assert_eq!(pulses.0, [Pulse::Asked, sign, Pulse::Output]);
    }
    let mock = Mock::default();
    let mut client = mock.connect("Codex");
    let mut pulses = Pulses::default();
    for method in ["account/rateLimits/updated", "item/started"] {
        mock.input
            .borrow_mut()
            .push_back(json!({"method":method,"params":{}}));
        client.receive(&mut pulses)?;
    }
    assert_eq!(pulses.0, [Pulse::Output]);
    Ok(())
}

#[test]
fn fast_control_is_opt_in_and_never_uses_the_message_inbox_or_replays_input() -> Result<()> {
    #[derive(Default)]
    struct Settings {
        change: Option<bool>,
        applied: Option<bool>,
    }
    impl Sink for Settings {
        fn take_fast(&mut self, session: &str) -> Result<Option<bool>> {
            assert_eq!(session, "thread");
            Ok(self.change.take())
        }
        fn fast_applied(&mut self, session: &str, enabled: bool) -> Result<()> {
            assert_eq!(session, "thread");
            self.applied = Some(enabled);
            Ok(())
        }
        fn take(&mut self) -> Result<Option<(i64, String)>> {
            panic!("no message expected")
        }
    }
    let mock = Mock::default();
    let mut client = mock.connect("Claude");
    client.opts.fast = Some(false);
    let mut settings = Settings {
        change: Some(true),
        ..Default::default()
    };
    let receive = |s: &mut Session, sink: &mut Settings| -> Result<()> {
        mock.input.borrow_mut().push_back(json!({"type":"fixture"}));
        s.next_fast = Some(Instant::now());
        s.receive(sink).map(|_| ())
    };
    receive(&mut client, &mut settings)?;
    assert_eq!(settings.change, Some(true)); // A turn-only adapter never consumes it.
    client.fast_control = Some(|s, enabled| s.send(json!({"type":"control","enabled":enabled})));
    receive(&mut client, &mut settings)?;
    receive(&mut client, &mut settings)?;
    assert_eq!(
        mock.output.borrow().as_slice(),
        &[json!({"type":"control","enabled":true})]
    );
    assert_eq!(settings.applied, None);
    assert_eq!((client.calls, client.steers), (0, 0));
    settings.change = Some(false);
    client.fast_control = Some(|_, _| Err(Problem("login")));
    assert_eq!(
        receive(&mut client, &mut settings),
        Err(Problem("protocol"))
    );
    assert!(settings.change.is_none());
    assert_eq!(mock.output.borrow().len(), 1);
    let mock = Mock::default();
    let mut resumed = mock.connect("Claude");
    resumed.started = false;
    resumed.opts.fast = Some(true);
    resumed.fast_applied = Some(FastState::Applied(false));
    mock.input
        .borrow_mut()
        .push_back(json!({"type":"result","subtype":"success","result":"done"}));
    assert_eq!(resumed.prompt("ordinary", &mut settings)?, "done");
    assert_eq!(settings.applied, Some(false));
    assert_eq!(
        mock.output.borrow().as_slice(),
        &[json!({"type":"user","message":{"role":"user","content":"ordinary"}})]
    );
    let mut fresh = mock.connect("Claude");
    fresh.started = false;
    fresh.opts.session.clear();
    fresh.opts.fast = Some(true);
    fresh.fast_applied = Some(FastState::Applied(true));
    mock.input.borrow_mut().push_back(
        json!({"session_id":"thread","type":"result","subtype":"success","result":"ok"}),
    );
    assert_eq!(fresh.prompt("new", &mut settings)?, "ok");
    assert_eq!(settings.applied, Some(true));
    assert!(fresh.fast_applied.is_none());
    Ok(())
}

#[test]
fn codex_can_compact_on_resume_before_session_start() -> Result<()> {
    let mock = Mock::default();
    let mut s = mock.codex()?;
    let mut p = scope();
    p["item"] = json!({"type":"contextCompaction","id":"compact"});
    let original = s.hook_deadline.unwrap();
    s.codex_notice("item/started", &p, &mut ())?;
    let compact = s.hook_deadline.unwrap();
    assert!(compact > original);
    s.codex_notice("item/started", &p, &mut ())?;
    let mut retry = scope();
    retry["willRetry"] = json!(true);
    s.codex_notice("error", &retry, &mut ())?;
    assert_eq!(s.hook_deadline, Some(compact));
    s.codex_notice("item/completed", &p, &mut ())?;
    assert!(s.hook_deadline.unwrap() < compact);
    let after = s.hook_deadline;
    s.codex_notice("item/completed", &p, &mut ())?;
    assert_eq!(s.hook_deadline, after);
    assert!(!s.seen("tool", "compact"));
    *mock.proof.borrow_mut() = Some("Codex");
    let mut answer = scope();
    answer["delta"] = json!("continued");
    s.codex_notice("item/agentMessage/delta", &answer, &mut ())?;
    assert_eq!(s.text, "continued");
    assert!(s.hook_deadline.is_none() && mock.proof.borrow().is_none());
    assert_eq!(s.calls, 1);
    Ok(())
}

#[test]
fn codex_compaction_failure_does_not_imply_a_broken_hook_or_allow_replay() -> Result<()> {
    let mock = Mock::default();
    let mut s = mock.codex()?;
    let mut p = scope();
    p["item"] = json!({"type":"contextCompaction","id":"compact"});
    s.codex_notice("item/started", &p, &mut ())?;
    p["item"] = json!({"type":"userMessage","id":"echo"});
    for method in ["item/started", "item/completed"] {
        s.codex_notice(method, &p, &mut ())?;
    }
    let mut err = scope();
    err.merge(json!({"willRetry":false,"error":{"codexErrorInfo":"usageLimitExceeded"}}));
    assert_eq!(
        s.codex_notice("error", &err, &mut ()),
        Err(Problem("provider"))
    );
    assert_eq!(s.calls, 1);
    assert!(s.text.is_empty() && mock.output.borrow().is_empty());
    s.hook_deadline = Some(Instant::now());
    assert_eq!(s.check_hook(false), Err(Problem("timeout")));
    Ok(())
}

#[test]
fn codex_compaction_is_scoped_and_never_proves_the_hook() -> Result<()> {
    let mock = Mock::default();
    let mut s = mock.codex()?;
    let mut cards = Cards::default();
    let mut p = scope();
    p["item"] = json!({"type":"contextCompaction","id":"compact"});
    let mut wrong = p.clone();
    wrong["turnId"] = json!("other");
    assert_eq!(
        s.codex_notice("item/started", &wrong, &mut cards),
        Err(Problem("protocol"))
    );
    s.codex_notice("item/started", &p, &mut cards)?;
    wrong = p.clone();
    wrong["item"]["id"] = json!("other");
    assert_eq!(
        s.codex_notice("item/completed", &wrong, &mut cards),
        Err(Problem("protocol"))
    );
    let mut request = scope();
    request["command"] = json!("example");
    assert_eq!(
        s.codex_request(codex::REQUESTS[0], &request, &mut cards),
        Err(Problem("codex_session"))
    );
    s.codex_notice("item/completed", &p, &mut cards)?;
    p["item"] = json!({"type":"agentMessage","text":"unverified"});
    assert_eq!(
        s.codex_notice("item/completed", &p, &mut cards),
        Err(Problem("codex_session"))
    );
    assert!(s.text.is_empty() && cards.0.is_empty());
    s.hook_deadline = Some(Instant::now());
    assert_eq!(s.check_hook(false), Err(Problem("codex_session")));
    Ok(())
}

#[test]
fn codex_requires_its_own_proof_before_any_answer_or_permission() -> Result<()> {
    let mock = Mock::default();
    let mut s = mock.codex()?;
    let mut cards = Cards::default();
    *mock.proof.borrow_mut() = Some("Claude");
    let mut request = scope();
    request["command"] = json!("example");
    for method in ["item/started", "item/agentMessage/delta"] {
        assert_eq!(
            s.codex_notice(method, &request, &mut cards),
            Err(Problem("codex_session"))
        );
    }
    assert_eq!(
        s.codex_request(codex::REQUESTS[0], &request, &mut cards),
        Err(Problem("codex_session"))
    );
    assert!(cards.0.is_empty());
    *mock.proof.borrow_mut() = Some("Codex");
    assert_eq!(
        s.codex_request(codex::REQUESTS[0], &request, &mut cards)?["decision"],
        "accept"
    );
    assert!(mock.proof.borrow().is_none());
    assert_eq!(
        s.codex_request(codex::REQUESTS[0], &request, &mut cards)?["decision"],
        "decline"
    );
    request["command"] = json!("different");
    assert_eq!(
        s.codex_request(codex::REQUESTS[0], &request, &mut cards),
        Err(Problem("protocol"))
    );
    assert_eq!(cards.0.len(), 1);
    Ok(())
}

#[test]
fn ambiguous_or_mismatched_codex_requests_never_reach_a_card() -> Result<()> {
    let mock = Mock::default();
    let mut s = mock.codex()?;
    *mock.proof.borrow_mut() = Some("Codex");
    let mut cards = Cards::default();
    let mut p = scope();
    for m in &codex::REQUESTS[..2] {
        assert_eq!(s.codex_request(m, &p, &mut cards)?["decision"], "decline");
    }
    p.merge(json!({"command":"example","availableDecisions":["acceptForSession"]}));
    assert_eq!(
        s.codex_request(codex::REQUESTS[0], &p, &mut cards)?["decision"],
        "decline"
    );
    p["availableDecisions"] = json!(["accept"]);
    s.opts.read_only = true;
    assert_eq!(
        s.codex_request(codex::REQUESTS[0], &p, &mut cards)?["decision"],
        "decline"
    );
    for field in ["threadId", "turnId"] {
        let mut mismatch = scope();
        mismatch[field] = json!("different");
        assert_eq!(
            s.codex_request(codex::REQUESTS[0], &mismatch, &mut cards),
            Err(Problem("protocol"))
        );
    }
    s.handle(
        &json!({"id":2,"method":"session/request_permission","params":p}),
        &mut cards,
    )?;
    assert_eq!(mock.output.borrow()[0]["error"]["code"], -32601);
    assert!(cards.0.is_empty());
    Ok(())
}

#[test]
fn codex_approvals_preserve_the_exact_file_and_permission_scope() -> Result<()> {
    let mock = Mock::default();
    let mut s = mock.codex()?;
    *mock.proof.borrow_mut() = Some("Codex");
    let mut p = scope();
    let mut cards = Cards::default();
    let changes = json!([{"path":"one.txt","diff":"content"}]);
    p["item"] = json!({"id":"item","type":"fileChange","changes":changes});
    s.codex_notice("item/started", &p, &mut cards)?;
    assert_eq!(
        s.codex_request(codex::REQUESTS[1], &scope(), &mut cards)?["decision"],
        "accept"
    );
    assert_eq!(cards.0[0]["changes"], changes);
    let mut p = scope();
    p["permissions"] = json!({"network":{"enabled":true}});
    assert_eq!(
        s.codex_request(codex::REQUESTS[2], &p, &mut cards)?,
        json!({"permissions":p["permissions"],"scope":"turn"})
    );
    assert_eq!(cards.0[1], p);
    Ok(())
}

#[test]
fn acp_accepts_exactly_one_unambiguous_once_option_in_the_right_session() -> Result<()> {
    check_agy_permission(Mode::Ask)?;
    check_agy_permission(Mode::Yolo)
}

fn check_agy_permission(mode: Mode) -> Result<()> {
    let mock = Mock::default();
    let mut s = mock.connect_in("Agy", mode);
    let mut cards = Cards::default();
    let mut p = json!({"sessionId":"thread","toolCall":{"title":"Run manage_task","toolCallId":"call",
        "kind":"other","name":"manage_task","status":"pending"}});
    let allow = json!({"kind":"allow_once","optionId":"once"});
    let valid = json!([allow,{"kind":"allow_always","optionId":"always"}]);
    p["options"] = valid.clone();
    s.hook_deadline = Some(Instant::now() + Duration::from_secs(10));
    let request = acp::REQUESTS[0];
    assert_eq!(
        s.acp_request(request, &p, &mut cards),
        Err(Problem("agy_session"))
    );
    *mock.proof.borrow_mut() = Some("Agy");
    for options in [
        json!([]),
        json!([{"kind":"allow_always","optionId":"always"}]),
        json!([allow,{"optionId":"once","kind":"reject_once"}]),
        json!([allow,{"optionId":"two","kind":"allow_once"}]),
    ] {
        p["options"] = options;
        assert_eq!(
            s.acp_request(request, &p, &mut cards)?["outcome"]["outcome"],
            "cancelled"
        );
    }
    p["options"] = valid;
    p["sessionId"] = json!("other");
    assert_eq!(
        s.acp_request(request, &p, &mut cards),
        Err(Problem("protocol"))
    );
    assert!(cards.0.is_empty());
    p["sessionId"] = json!("thread");
    assert_eq!(
        s.acp_request(request, &p, &mut cards)?["outcome"],
        json!({"outcome":"selected","optionId":"once"})
    );
    assert_eq!(
        s.acp_request(request, &p, &mut cards)?["outcome"]["outcome"],
        "cancelled"
    );
    assert_eq!(cards.0.len(), usize::from(mode != Mode::Yolo));
    Ok(())
}

#[test]
fn only_an_active_agy_yolo_turn_may_skip_the_permission_card() -> Result<()> {
    struct Stopped;
    impl Sink for Stopped {
        fn tick(&mut self, force: bool) -> Result<()> {
            assert!(force);
            Err(Problem("stale"))
        }
    }
    let request = acp::REQUESTS[0];
    let p = json!({"sessionId":"thread","toolCall":{"title":"Run update_steps","toolCallId":"steps",
        "kind":"other","name":"update_steps","status":"pending"},
        "options":[{"kind":"allow_once","optionId":"once"}]});
    let mock = Mock::default();
    let mut cards = Cards::default();
    let agy = || mock.connect_in("Agy", Mode::Yolo);
    assert_eq!(
        agy().acp_request(request, &p, &mut cards)?["outcome"]["optionId"],
        "once"
    );
    assert_eq!(
        agy().acp_request(request, &p, &mut Stopped),
        Err(Problem("stale"))
    );
    let mut idle = agy();
    idle.opts.idle = true;
    assert_eq!(
        idle.acp_request(request, &p, &mut cards),
        Err(Problem("inactive"))
    );
    let mut read = agy();
    read.opts.read_only = true;
    assert_eq!(
        read.acp_request(request, &p, &mut cards)?["outcome"]["outcome"],
        "cancelled"
    );
    assert!(cards.0.is_empty());
    let mut limited = agy();
    limited.effective = Mode::Limited;
    for mut s in [limited, mock.connect_in("Grok", Mode::Yolo)] {
        s.acp_request(request, &p, &mut cards)?;
    }
    assert_eq!(cards.0.len(), 2);
    Ok(())
}

#[test]
fn codex_validates_the_whole_form_before_accepting_any_answers() -> Result<()> {
    let mock = Mock::default();
    let mut s = mock.codex()?;
    *mock.proof.borrow_mut() = Some("Codex");
    let mut p = scope();
    p["questions"] = json!([{"question":"one","id":"a","options":[{"label":"yes"}]},
        {"question":"two","id":"b","isSecret":true}]);
    let mut cards = Cards::default();
    let method = "item/tool/requestUserInput";
    assert_eq!(
        s.codex_request(method, &p, &mut cards),
        Err(Problem("protocol"))
    );
    p["questions"][1]["isSecret"] = false.into();
    p["questions"][1]["id"] = "a".into();
    assert_eq!(
        s.codex_request(method, &p, &mut cards),
        Err(Problem("protocol"))
    );
    p["questions"][1]["id"] = "b".into();
    p["url"] = "https://example.org".into();
    assert_eq!(
        s.codex_request(method, &p, &mut cards),
        Err(Problem("protocol"))
    );
    assert!(cards.0.is_empty());
    p["url"] = Value::Null;
    assert_eq!(
        s.codex_request(method, &p, &mut cards)?["answers"],
        json!({"a":{"answers":["yes"]},"b":{"answers":["yes"]}})
    );
    assert_eq!(cards.0[0]["index"], 1);
    assert_eq!(cards.0[0]["total"], 2);
    assert_eq!(cards.0[0]["custom"], false);
    assert_eq!(cards.0[1]["index"], 2);
    assert_eq!(cards.0[1]["custom"], true);
    Ok(())
}

#[test]
fn grok_binds_each_extension_to_the_session_and_never_approves_a_plan() -> Result<()> {
    let mock = Mock::default();
    let mut s = mock.connect("Grok");
    s.opts.proposing = true;
    s.opts.restrict(&capabilities("Grok"));
    let mut cards = Cards::default();
    let ask = "_x.ai/ask_user_question";
    let mut p = json!({"sessionId":"wrong","toolCallId":"question","mode":"plan",
        "questions":[{"question":"pick","options":[{"label":"yes"}]}]});
    assert_eq!(s.acp_request(ask, &p, &mut cards), Err(Problem("protocol")));
    p["sessionId"] = "thread".into();
    for key in ["url", "isSecret"] {
        let mut unsafe_request = p.clone();
        unsafe_request["toolCallId"] = key.into();
        unsafe_request["questions"][0][key] = true.into();
        assert_eq!(
            s.acp_request(ask, &unsafe_request, &mut cards),
            Err(Problem("protocol"))
        );
    }
    assert!(!acp::accepts("Agy", ask));
    assert!(cards.0.is_empty());
    assert_eq!(
        s.acp_request(ask, &p, &mut cards)?["answers"]["pick"],
        json!(["yes"])
    );
    assert_eq!(s.acp_request(ask, &p, &mut cards), Err(Problem("protocol")));
    let exit = json!({"sessionId":"thread","toolCallId":"exit","planContent":"plan"});
    assert_eq!(
        s.acp_request("_x.ai/exit_plan_mode", &exit, &mut cards)?["outcome"],
        "abandoned"
    );
    assert_eq!(s.proposal.as_deref(), Some("plan"));
    assert_eq!(cards.0.len(), 1);
    Ok(())
}

#[test]
fn elicitation_maps_display_labels_to_original_values_for_all_required_fields() -> Result<()> {
    let mut s = Mock::default().connect("Grok");
    let mut cards = Cards::default();
    let mut p = json!({"sessionId":"thread","mode":"form","message":"select",
    "requestedSchema":{"type":"object","required":["a","b"],"properties":{
        "a":{"type":"string","oneOf":[{"title":"yes","const":"a_id"}]},
        "b":{"type":"array","items":{"type":"string","enum":["b_id"],"enumNames":["yes"]}}
    }}});
    let method = "elicitation/create";
    p["requestedSchema"]["properties"]["b"]["minItems"] = 2.into();
    assert_eq!(s.acp_request(method, &p, &mut cards)?["action"], "decline");
    assert!(cards.0.is_empty());
    p["requestedSchema"]["properties"]["b"]["minItems"] = 1.into();
    assert_eq!(
        s.acp_request(method, &p, &mut cards)?["content"],
        json!({"a":"a_id","b":["b_id"]})
    );
    assert_eq!(cards.0.len(), 2);
    Ok(())
}

#[test]
fn claude_exit_submits_the_plan_but_denies_the_mode_change() -> Result<()> {
    let mock = Mock::default();
    let mut s = mock.connect("Claude");
    s.opts.proposing = true;
    s.opts.mode = Mode::Yolo;
    s.opts.native = true;
    s.opts.restrict(&capabilities("Claude"));
    assert!(s.opts.read_only && !s.opts.native);
    assert_eq!(s.opts.mode, Mode::Ask);
    let mut cards = Cards::default();
    let request = json!({"type":"control_request","request_id":"exit",
        "request":{"subtype":"can_use_tool","tool_name":"ExitPlanMode","tool_use_id":"submit",
        "input":{"plan":"plan"}}});
    s.handle(&request, &mut cards)?;
    assert_eq!(
        mock.output.borrow()[0]["response"]["response"]["behavior"],
        "deny"
    );
    assert_eq!(s.proposal.as_deref(), Some("plan"));
    assert!(s.done && cards.0.is_empty());
    Ok(())
}

#[test]
fn elicitation_cannot_open_a_url_collect_a_secret_or_return_an_unknown_choice() -> Result<()> {
    let mut s = Mock::default().connect("Grok");
    let mut cards = Cards::default();
    let mut p = json!({"sessionId":"thread","mode":"url","message":"select",
        "requestedSchema":{"type":"object","properties":{"answer":{"type":"string","enum":["no"]}}}});
    let request = "elicitation/create";
    assert_eq!(s.acp_request(request, &p, &mut cards)?["action"], "decline");
    p["mode"] = json!("form");
    p["requestedSchema"]["properties"]["answer"]["format"] = json!("password");
    assert_eq!(s.acp_request(request, &p, &mut cards)?["action"], "decline");
    assert!(cards.0.is_empty());
    p["requestedSchema"]["properties"]["answer"]
        .as_object_mut()
        .unwrap()
        .remove("format");
    assert_eq!(s.acp_request(request, &p, &mut cards)?["action"], "decline");
    p["requestedSchema"]["properties"]["answer"]["enum"] = json!(["yes", "no"]);
    assert_eq!(
        s.acp_request(request, &p, &mut cards)?["content"]["answer"],
        "yes"
    );
    Ok(())
}

#[test]
fn claude_rejects_agent_tools_outside_native_mode_and_reused_request_ids() -> Result<()> {
    let mock = Mock::default();
    let mut s = mock.connect("Claude");
    let mut cards = Cards::default();
    let mut control = json!({"type":"control_request","request":{"subtype":"can_use_tool","input":{"command":"example"}}});
    for tool in [
        "Agent",
        "Task",
        "Workflow",
        "TeamCreate",
        "EnterWorktree",
        "",
    ] {
        control["request_id"] = json!(format!("id-{tool}"));
        control["request"]["tool_name"] = json!(tool);
        s.handle(&control, &mut cards)?;
        assert_eq!(
            mock.output.borrow().last().unwrap()["response"]["response"]["behavior"],
            "deny"
        );
    }
    assert!(cards.0.is_empty());
    control["request"]["tool_name"] = json!("Bash");
    assert_eq!(s.handle(&control, &mut cards), Err(Problem("protocol")));
    control["request_id"] = json!("new");
    s.handle(&control, &mut cards)?;
    s.handle(&control, &mut cards)?;
    assert_eq!(cards.0.len(), 1);
    control["session_id"] = json!("other");
    assert_eq!(s.handle(&control, &mut cards), Err(Problem("resume")));
    Ok(())
}

#[test]
fn only_final_provider_refusals_allow_a_quota_fallback() -> Result<()> {
    let mock = Mock::default();
    let mut s = mock.codex()?;
    *mock.proof.borrow_mut() = Some("Codex");
    let mut err = scope();
    err.merge(json!({"willRetry":true,"error":{"codexErrorInfo":"usageLimitExceeded"}}));
    s.codex_notice("error", &err, &mut ())?;
    err["willRetry"] = json!(false);
    assert_eq!(
        s.codex_notice("error", &err, &mut ()),
        Err(Problem("usage_limit"))
    );
    let mut claude = mock.connect("Claude");
    claude.handle(
        &json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected"}}),
        &mut (),
    )?;
    assert_eq!(
        claude.handle(&json!({"type":"result","is_error":true}), &mut ()),
        Err(Problem("usage_limit"))
    );
    for (method, expected) in [
        ("session/new", "provider"),
        ("session/prompt", "usage_limit"),
    ] {
        let mut acp = mock.connect("Grok");
        mock.input
            .borrow_mut()
            .push_back(json!({"id":1,"jsonrpc":"2.0","error":{"code":429,"message":"limited"}}));
        assert_eq!(acp.rpc(method, json!({}), &mut ()), Err(Problem(expected)));
    }
    Ok(())
}

#[test]
fn read_only_and_forked_turns_cannot_enable_yolo_or_native_agents() {
    for agent in AGENTS {
        for (read_only, fork) in [(true, false), (false, true)] {
            let mut opts = Options {
                read_only,
                fork,
                mode: Mode::Yolo,
                native: true,
                ..Default::default()
            };
            opts.restrict(&capabilities(agent));
            assert_eq!(opts.mode, Mode::Ask);
            assert!(!opts.native);
        }
    }
}

#[test]
fn mismatched_responses_and_reused_ids_are_never_reinterpreted_as_new_messages() -> Result<()> {
    for bad in [
        json!({"id":2,"result":{}}),
        json!({"id":1,"result":{},"error":{}}),
        json!({"id":1,"error":null}),
    ] {
        let mock = Mock::default();
        let mut s = mock.connect("Codex");
        mock.input.borrow_mut().push_back(bad);
        assert_eq!(s.rpc("read", json!({}), &mut ()), Err(Problem("protocol")));
    }
    let mock = Mock::default();
    let mut s = mock.connect("Claude");
    let first = json!({"type":"assistant","uuid":"unique","message":"first"});
    mock.input.borrow_mut().extend([
        first.clone(),
        first.clone(),
        json!({"type":"assistant","uuid":"unique","message":"second"}),
    ]);
    assert_eq!(s.receive(&mut ())?, Some(first));
    assert_eq!(s.receive(&mut ()), Err(Problem("protocol")));
    Ok(())
}

#[test]
fn sent_turns_exclude_steering_control_and_acp_quota_messages() -> Result<()> {
    let mock = Mock::default();
    let mut codex = mock.codex()?;
    codex.codex_steer(1, "extra")?;
    codex.send(json!({"method":"turn/start"}))?;
    assert_eq!((codex.calls, codex.steers), (2, 1));
    let mut claude = mock.connect("Claude");
    claude.send(json!({"type":"control_request"}))?;
    claude.send(json!({"type":"user"}))?;
    claude.send(json!({"type":"user","uuid":"note"}))?;
    assert_eq!((claude.calls, claude.steers), (1, 1));
    let mut acp = mock.connect("Agy");
    acp.send(json!({"method":"session/prompt"}))?;
    acp.send(json!({"method":"session/prompt","params":{"prompt":[{"text":"/usage"}]}}))?;
    assert_eq!((acp.calls, acp.steers), (1, 0));
    Ok(())
}

#[test]
fn a_session_continues_only_for_the_login_that_made_it() -> Result<()> {
    let mock = Mock::default();
    let mut s = mock.connect("Codex");
    assert_eq!(s.identity(), "");
    s.signed_in("me".into())?;
    let mine = s.identity();
    assert!(!mine.is_empty() && !mine.contains("me"));
    s.signed_in("other".into())?;
    s.opts.account = mine.clone();
    assert_eq!(s.signed_in("other".into()), Err(Problem("resume")));
    s.signed_in("me".into())?;
    // The same login proves nothing about a different session.
    s.opts.session = "another".into();
    assert_eq!(s.signed_in("me".into()), Err(Problem("resume")));
    Ok(())
}

#[test]
fn context_is_the_last_request_and_not_the_sum_of_a_turn() -> Result<()> {
    let mock = Mock::default();
    let mut codex = mock.codex()?;
    codex.opts.metered = true;
    let usage = |n: i64| json!({"inputTokens":n,"cachedInputTokens":0,"outputTokens":1});
    for (thread, last) in [("thread", 50), ("thread", 70), ("helper", 900)] {
        let p = json!({"threadId":thread,"turnId":"turn","tokenUsage":{"total":usage(5000),"last":usage(last)}});
        codex.codex_notice("thread/tokenUsage/updated", &p, &mut ())?;
    }
    assert_eq!(codex.context, 71);
    let mut claude = mock.connect("Claude");
    claude.opts.metered = true;
    for (id, input) in [("a", 40), ("b", 60)] {
        let start = json!({"type":"message_start","message":{"id":id,"usage":{"input_tokens":input,"cache_read_input_tokens":5}}});
        let end = json!({"type":"message_delta","delta":{},"usage":{"output_tokens":3}});
        for event in [start, end] {
            claude.handle(&json!({"type":"stream_event","event":event}), &mut ())?;
        }
    }
    assert_eq!(claude.context, 68);
    // Without a report per request, the total is the safe side.
    let mut claude = mock.connect("Claude");
    claude.opts.metered = true;
    let usage = json!({"input_tokens":10,"cache_read_input_tokens":20,"output_tokens":3});
    let result = json!({"type":"result","subtype":"success","result":"ok","usage":usage});
    claude.handle(&result, &mut ())?;
    assert_eq!(claude.context, 33);
    assert_eq!(mock.connect("Grok").context, 0);
    Ok(())
}

#[test]
fn restricted_acp_sessions_override_host_defaults_even_on_resume() -> Result<()> {
    for (agent, offered) in [("Grok", false), ("Agy", true), ("Agy", false)] {
        let mock = Mock::default();
        let mut s = mock.connect(agent);
        s.opts.read_only = true;
        s.opts.mode = Mode::Yolo;
        s.opts.restrict(&capabilities(agent));
        let modes = if offered {
            json!([{"id":"plan"}])
        } else {
            json!([])
        };
        for (i, result) in [
            json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true}}),
            json!({"sessionId":"thread","modes":{"availableModes":modes}}),
            json!({}),
        ]
        .into_iter()
        .enumerate()
        {
            mock.input
                .borrow_mut()
                .push_back(json!({"id":i+1,"jsonrpc":"2.0","result":result}));
        }
        let answer = s.acp_open(&mut ());
        let out = mock.output.borrow();
        assert_eq!(out[1]["method"], "session/load");
        if agent == "Grok" {
            answer?;
            assert_eq!(
                out[1]["params"]["_meta"],
                json!({"autoMode":false,"yoloMode":false})
            );
        } else if offered {
            answer?;
            assert_eq!(out[2]["params"]["modeId"], "plan");
        } else {
            assert_eq!(answer, Err(Problem("permission_mode")));
        }
    }
    Ok(())
}
