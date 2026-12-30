//! Exercise the real framing/dispatch paths with in-memory provider responses.
use super::*;

#[derive(Default)]
struct Changes {
    next: Option<bool>,
    applied: Vec<bool>,
    state: FastState,
}
impl Sink for Changes {
    fn take_fast(&mut self, session: &str) -> Result<Option<bool>> {
        assert_eq!(session, "thread");
        Ok(self.next.take())
    }
    fn fast_applied(&mut self, session: &str, enabled: bool) -> Result<()> {
        self.fast_state(session, FastState::Applied(enabled))
    }
    fn fast_state(&mut self, session: &str, state: FastState) -> Result<()> {
        assert_eq!(session, "thread");
        self.state = state;
        self.applied.extend(state.applied());
        Ok(())
    }
}

fn options(enabled: bool) -> Options {
    Options {
        profile: json!({"model":"m","effort":"high"}),
        fast: Some(enabled),
        session: "thread".into(),
        ..Default::default()
    }
}

impl Mock {
    fn event(&self, client: &mut Session, sink: &mut Changes, message: Value) -> Result<()> {
        client.next_fast = Some(Instant::now());
        self.input.borrow_mut().push_back(message);
        let m = client.receive(sink)?.unwrap();
        client.handle(&m, sink)?;
        client.publish_fast(sink)
    }
    fn last(&self) -> Value {
        self.output.borrow().last().unwrap().clone()
    }
    fn open_codex(
        &self,
        opts: Options,
        mut row: Value,
        reported: Value,
        features: Value,
    ) -> Result<Session> {
        row.merge(json!({"model":"m","supportedReasoningEfforts":[{"reasoningEffort":"high"}]}));
        let mut s = Session::connected("Codex", Path::new("."), opts, Box::new(self.clone()));
        let hook = json!({"handlerType":"command","eventName":"start","command":"dgl",
            "enabled":true,"trustStatus":"trusted"});
        for (i, result) in [
            json!({}),
            json!({"account":{"type":"mock"}}),
            json!({"data":[{"hooks":[hook]}]}),
            json!({"data":[{"model":"hidden","hidden":true,"serviceTiers":[{"id":"priority"}]},
                {"model":"other","serviceTiers":[{"id":"ultrafast"},{"id":"flex"}]},
                {"model":"plain","serviceTiers":[],"additionalSpeedTiers":["fast"]},row]}),
            json!({"thread":{"id":"thread"},"model":"m","serviceTier":reported}),
        ]
        .into_iter()
        .enumerate()
        {
            self.input
                .borrow_mut()
                .push_back(json!({"id":i+1,"result":result}));
        }
        if !features.is_null() {
            self.input.borrow_mut().push_back(features);
        }
        s.start(&json!([["start", "dgl"]]), &mut ())?;
        assert!(self.input.borrow().is_empty());
        Ok(s)
    }
    fn begin_codex(&self, s: &mut Session, sink: &mut Changes) -> Result<()> {
        s.started = true;
        s.publish_fast(sink)?;
        self.input
            .borrow_mut()
            .push_back(json!({"id":s.serial+1,"result":{"turn":{"id":"turn"}}}));
        s.codex_submit("original", sink)?;
        *self.proof.borrow_mut() = Some("Codex");
        Ok(())
    }
    fn server_followup(&self, s: &mut Session, sink: &mut Changes) -> Result<()> {
        s.opts.native = true;
        s.crew.insert("child".into());
        let sent = self.output.borrow().len();
        self.event(
            s,
            sink,
            json!({"method":"turn/completed","params":{
            "threadId":"thread","turn":{"id":"turn","status":"completed"}}}),
        )?;
        self.event(
            s,
            sink,
            json!({"method":"turn/started","params":{
            "threadId":"thread","turn":{"id":"follow"}}}),
        )?;
        assert_eq!(self.output.borrow().len(), sent);
        assert!(s.fast_applied.is_none());
        assert_eq!(sink.state, FastState::Unknown);
        Ok(())
    }
}

fn catalog() -> Value {
    json!({"serviceTiers":[{"id":"priority","name":"Fast"}],"defaultServiceTier":"priority"})
}
fn features(step: bool) -> Value {
    json!({"id":6,"result":{"data":[{"name":"step_model_switching","enabled":step}]}})
}
fn progress() -> Value {
    json!({"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"turn","delta":"ok"}})
}
fn codex_settings(turn: &str, tier: &str) -> Value {
    json!({"method":"thread/settings/updated","params":{"threadId":"thread","turnId":turn,
        "threadSettings":{"model":"m","serviceTier":tier}}})
}

#[test]
fn codex_catalog_and_version_specific_tiers_apply_to_new_and_resumed_threads() -> Result<()> {
    for (row, on, off) in [
        (
            json!({"additionalSpeedTiers":["fast"]}),
            json!("fast"),
            Value::Null,
        ),
        (
            json!({"serviceTiers":[{"id":"priority"}]}),
            json!("priority"),
            Value::Null,
        ),
        (catalog(), json!("priority"), json!("default")),
    ] {
        for enabled in [true, false] {
            let mock = Mock::default();
            let mut opts = options(enabled);
            if enabled {
                opts.session.clear();
            }
            let expected = if enabled { &on } else { &off };
            let mut s = mock.open_codex(opts, row.clone(), expected.clone(), features(false))?;
            assert_eq!(s.fast_models, BTreeSet::from(["m".to_owned()]));
            assert_eq!(s.fast_applied, Some(FastState::Applied(enabled)));
            let mut sink = Changes::default();
            mock.begin_codex(&mut s, &mut sink)?;
            let out = mock.output.borrow();
            assert_eq!(
                out[5]["method"],
                if enabled {
                    "thread/start"
                } else {
                    "thread/resume"
                }
            );
            assert_eq!(out[5]["params"].get("serviceTier"), Some(expected));
            assert_eq!(out[6]["params"]["threadId"], "thread");
            assert_eq!(out[7]["params"].get("serviceTier"), Some(expected));
            assert_eq!(out[7]["params"]["effort"], "high");
            assert_eq!(out[7]["params"]["input"][0]["text"], "original");
            assert_eq!(sink.applied, [enabled]);
            assert!(s.fast_control.is_none());
        }
    }
    Ok(())
}

#[test]
fn codex_unsupported_models_and_disabled_features_do_not_offer_fast() -> Result<()> {
    for (row, off) in [
        (json!({}), None),
        (
            json!({"serviceTiers":["priority",{"name":"Fast","id":"other"}]}),
            Some(Value::Null),
        ),
        (
            json!({"serviceTiers":[],"additionalSpeedTiers":["fast"]}),
            Some(Value::Null),
        ),
        (
            json!({"serviceTiers":[],"defaultServiceTier":null}),
            Some(json!("default")),
        ),
    ] {
        let mock = Mock::default();
        let mut s = mock.open_codex(options(true), row, Value::Null, Value::Null)?;
        assert!(s.fast_models.is_empty() && s.opts.fast.is_none());
        mock.begin_codex(&mut s, &mut Changes::default())?;
        assert_eq!(
            mock.output.borrow()[5]["params"].get("serviceTier"),
            off.as_ref()
        );
        assert_eq!(mock.last()["params"].get("serviceTier"), off.as_ref());
    }
    let mock = Mock::default();
    let disabled = json!({"id":6,"result":{"data":[{"name":"fast_mode","enabled":false},
        {"name":"step_model_switching","enabled":true}]}});
    let s = mock.open_codex(Options::default(), catalog(), Value::Null, disabled.clone())?;
    assert!(s.fast_models.is_empty() && s.fast_control.is_none());
    assert!(
        mock.output.borrow()[5]["params"]
            .get("serviceTier")
            .is_none()
    );
    let mock = Mock::default();
    let mut s = mock.open_codex(options(true), catalog(), json!("priority"), disabled)?;
    let mut sink = Changes::default();
    mock.begin_codex(&mut s, &mut sink)?;
    assert_eq!(mock.last()["params"]["serviceTier"], "default");
    assert!(sink.applied.is_empty() && s.fast_control.is_none());
    Ok(())
}

#[test]
fn codex_uncontrolled_calls_clear_global_and_parent_speed_without_polling() -> Result<()> {
    for (row, off) in [
        (json!({"additionalSpeedTiers":["fast"]}), Value::Null),
        (json!({"serviceTiers":[{"id":"priority"}]}), Value::Null),
        (catalog(), json!("default")),
    ] {
        for (source, fork, method) in [
            ("", false, "thread/start"),
            ("thread", false, "thread/resume"),
            ("parent", true, "thread/fork"),
            ("", true, "thread/start"),
        ] {
            let mock = Mock::default();
            let mut opts = options(true);
            opts.session = source.into();
            opts.fork = fork;
            opts.fast = fork.then_some(true);
            opts.restrict(&capabilities("Codex"));
            assert_eq!(opts.fast, None);
            let mut s = mock.open_codex(opts, row.clone(), json!("priority"), Value::Null)?;
            let mut sink = Changes {
                next: Some(true),
                ..Default::default()
            };
            mock.begin_codex(&mut s, &mut sink)?;
            mock.event(&mut s, &mut sink, progress())?;
            let out = mock.output.borrow();
            assert_eq!(out[5]["method"], method);
            assert_eq!(out[5]["params"].get("serviceTier"), Some(&off));
            assert_eq!(out[6]["method"], "turn/start");
            assert_eq!(out[6]["params"].get("serviceTier"), Some(&off));
            assert_eq!(out.len(), 7);
            assert!(sink.applied.is_empty() && s.fast_control.is_none());
            assert_eq!(sink.next, Some(true));
        }
    }
    Ok(())
}

#[test]
fn codex_null_in_a_priority_catalog_is_not_an_off_confirmation() -> Result<()> {
    for enabled in [false, true] {
        let mock = Mock::default();
        let mut s = mock.open_codex(options(enabled), catalog(), Value::Null, features(true))?;
        assert!(s.fast_applied.is_none());
        let mut sink = Changes::default();
        mock.begin_codex(&mut s, &mut sink)?;
        let notice = |thread: &str, model: &str, tier: Value| {
            json!({
            "method":"thread/settings/updated","params":{"threadId":thread,
            "threadSettings":{"model":model,"serviceTier":tier}}})
        };
        let expected = mock.last()["params"]["serviceTier"].clone();
        let mut stale = notice("thread", "m", expected.clone());
        stale["params"]["turnId"] = json!("old");
        for m in [
            stale,
            notice("thread", "m", Value::Null),
            notice("child", "m", expected.clone()),
            notice("thread", "other", expected.clone()),
        ] {
            mock.event(&mut s, &mut sink, m)?;
        }
        assert!(sink.applied.is_empty());
        mock.event(&mut s, &mut sink, notice("thread", "m", expected))?;
        assert_eq!(sink.applied, [enabled]);
    }
    Ok(())
}

#[test]
fn codex_live_control_requires_the_exact_active_turn_and_applied_status() -> Result<()> {
    for (reply, applied) in [
        (json!({"result":{"status":"applied"}}), true),
        (json!({"result":{"status":"targetUnavailable"}}), false),
        (
            json!({"result":{"status":"applied","serviceTier":"priority"}}),
            false,
        ),
        (
            json!({"result":{"status":"applied","threadId":"child"}}),
            false,
        ),
        (
            json!({"result":{"status":"applied","turnId":"previous"}}),
            false,
        ),
        (json!({"error":{"code":-32601}}), false),
        (json!({"result":{"status":"applied"},"error":{}}), false),
    ] {
        let mock = Mock::default();
        let mut s = mock.open_codex(options(true), catalog(), json!("priority"), features(true))?;
        let mut sink = Changes::default();
        mock.begin_codex(&mut s, &mut sink)?;
        sink.next = Some(false);
        mock.event(&mut s, &mut sink, progress())?;
        let request = mock.last();
        assert_eq!(request["method"], "turn/settings/update");
        assert_eq!(
            request["params"],
            json!({"threadId":"thread","turnId":"turn","serviceTier":"default"})
        );
        assert_eq!(sink.applied, [true]);
        let mut message = json!({"id":request["id"]});
        message.merge(reply);
        mock.input.borrow_mut().extend([message.clone(), message]);
        mock.event(&mut s, &mut sink, progress())?;
        assert_eq!(
            sink.applied,
            if applied {
                vec![true, false]
            } else {
                vec![true]
            }
        );
        assert_eq!(s.text, "okok");
        assert_eq!((s.calls, s.steers), (1, 0));
        assert_eq!(mock.output.borrow().len(), 9);
    }
    Ok(())
}

#[test]
fn codex_provider_started_followup_expires_the_prior_patch_without_new_input() -> Result<()> {
    let mock = Mock::default();
    let mut s = mock.open_codex(options(false), catalog(), json!("default"), features(true))?;
    let mut sink = Changes::default();
    mock.begin_codex(&mut s, &mut sink)?;
    sink.next = Some(true);
    s.opts.native = true;
    s.crew.insert("child".into());
    mock.event(&mut s, &mut sink, progress())?;
    let prior = mock.last();
    let ack = |m: &Value| json!({"id":m["id"],"result":{"status":"applied"}});
    mock.input.borrow_mut().push_back(ack(&prior));
    mock.event(
        &mut s,
        &mut sink,
        json!({"method":"turn/completed","params":{
        "threadId":"thread","turn":{"id":"turn","status":"completed"}}}),
    )?;
    mock.event(
        &mut s,
        &mut sink,
        json!({"method":"turn/started","params":{
        "threadId":"thread","turn":{"id":"turn"}}}),
    )?;
    assert_eq!(mock.last(), prior);
    mock.event(
        &mut s,
        &mut sink,
        json!({"method":"turn/started","params":{
        "threadId":"thread","turn":{"id":"follow"}}}),
    )?;
    let current = mock.last();
    assert_eq!(current["method"], "turn/settings/update");
    assert_eq!(
        current["params"],
        json!({"turnId":"follow","threadId":"thread","serviceTier":"priority"})
    );
    assert_ne!(current["id"], prior["id"]);
    mock.event(&mut s, &mut sink, codex_settings("follow", "priority"))?;
    assert_eq!(sink.applied, [false, true]);
    assert_eq!(sink.state, FastState::Unknown);
    mock.input.borrow_mut().extend([ack(&prior), ack(&current)]);
    mock.event(
        &mut s,
        &mut sink,
        json!({"method":"turn/completed","params":{
        "threadId":"thread","turn":{"id":"follow","status":"completed"}}}),
    )?;
    assert_eq!(sink.applied, [false, true, true]);
    assert_eq!(sink.state, FastState::Applied(true));
    assert_eq!((s.calls, s.steers), (1, 0));
    Ok(())
}

#[test]
fn codex_server_followup_reconfirms_the_same_selection_without_a_patch() -> Result<()> {
    for pending in [false, true] {
        let mock = Mock::default();
        let mut s = mock.open_codex(options(true), catalog(), json!("priority"), features(true))?;
        let mut sink = Changes::default();
        mock.begin_codex(&mut s, &mut sink)?;
        if pending {
            sink.next = Some(false);
            mock.event(&mut s, &mut sink, progress())?;
            assert_eq!(mock.last()["method"], "turn/settings/update");
            sink.next = Some(true); // Back to the thread baseline before the follow-up.
        }
        mock.server_followup(&mut s, &mut sink)?;
        assert!(s.fast_control.is_some() && sink.next.is_none());
        if pending {
            mock.input
                .borrow_mut()
                .push_back(json!({"id":mock.last()["id"],"result":{"status":"applied"}}));
        }
        mock.event(&mut s, &mut sink, codex_settings("turn", "priority"))?;
        assert_eq!(sink.state, FastState::Unknown);
        assert_eq!(sink.applied, [true]);
        mock.event(&mut s, &mut sink, codex_settings("follow", "priority"))?;
        assert_eq!(sink.state, FastState::Applied(true));
        assert_eq!(sink.applied, [true, true]);
    }
    Ok(())
}

#[test]
fn codex_server_followup_without_live_control_confirms_only_controlled_turns() -> Result<()> {
    for (choice, reported) in [
        (Some(false), "default"),
        (Some(false), "priority"),
        (None, "priority"),
    ] {
        let mock = Mock::default();
        let mut opts = options(false);
        opts.fast = choice;
        let flags = choice.map_or(Value::Null, |_| features(false));
        let mut s = mock.open_codex(opts, catalog(), json!(reported), flags)?;
        let mut sink = Changes::default();
        mock.begin_codex(&mut s, &mut sink)?;
        let previous = sink.applied.clone();
        sink.next = Some(true);
        mock.server_followup(&mut s, &mut sink)?;
        assert!(s.fast_control.is_none());
        mock.event(&mut s, &mut sink, codex_settings("turn", "default"))?;
        mock.event(&mut s, &mut sink, codex_settings("follow", "priority"))?;
        assert_eq!(sink.state, FastState::Unknown);
        assert_eq!(sink.applied, previous);
        mock.event(
            &mut s,
            &mut sink,
            json!({"method":"thread/settings/updated","params":{"threadId":"thread",
                "threadSettings":{"model":"m","serviceTier":"default"}}}),
        )?;
        assert_eq!(sink.next, Some(true));
        if choice.is_some() {
            assert_eq!(sink.state, FastState::Applied(false));
            assert_eq!(sink.applied, [reported == "priority", false]);
        } else {
            assert!(sink.applied.is_empty());
        }
    }
    Ok(())
}

#[test]
fn codex_followup_without_new_settings_never_replays_the_old_thread_tier() -> Result<()> {
    for live in [true, false] {
        let mock = Mock::default();
        let mut s = mock.open_codex(options(true), catalog(), json!("priority"), features(live))?;
        let mut sink = Changes::default();
        mock.begin_codex(&mut s, &mut sink)?;
        s.opts.native = true;
        s.crew.insert("child".into());
        sink.next = Some(false);
        mock.event(&mut s, &mut sink, progress())?;
        if live {
            mock.input
                .borrow_mut()
                .push_back(json!({"id":mock.last()["id"],"result":{"status":"applied"}}));
        }
        mock.event(
            &mut s,
            &mut sink,
            json!({"method":"turn/completed","params":{
            "threadId":"thread","turn":{"id":"turn","status":"completed"}}}),
        )?;
        let previous = sink.applied.clone();
        assert_eq!(previous, if live { vec![true, false] } else { vec![true] });
        s.crew.clear();
        let notice = |tier: &str| {
            json!({"method":"thread/settings/updated","params":{
            "threadId":"thread","threadSettings":{"model":"m","serviceTier":tier}}})
        };
        mock.input.borrow_mut().extend([
            notice("priority"),
            json!({"id":s.serial+1,"result":{"turn":{"id":"second"}}}),
        ]);
        s.codex_forward(&mut sink)?;
        assert_eq!(mock.last()["params"]["serviceTier"], "default");
        assert_eq!(sink.applied, previous);
        assert_eq!(sink.state, FastState::Unknown);
        mock.event(&mut s, &mut sink, notice("default"))?;
        assert_eq!(sink.state, FastState::Applied(false));
        mock.event(&mut s, &mut sink, notice("priority"))?;
        assert_eq!(sink.state, FastState::Applied(false));
    }
    Ok(())
}

#[test]
fn codex_unsupported_live_changes_wait_for_the_next_real_turn() -> Result<()> {
    for flags in [
        features(false),
        json!({"id":6,"error":{"code":-32601}}),
        features(true),
    ] {
        let mock = Mock::default();
        let mut s = mock.open_codex(options(false), catalog(), json!("default"), flags)?;
        let mut sink = Changes::default();
        mock.begin_codex(&mut s, &mut sink)?;
        sink.next = Some(true);
        s.opts.native = true;
        s.crew.insert("child".into());
        mock.event(
            &mut s,
            &mut sink,
            json!({"method":"turn/completed","params":{
            "threadId":"thread","turn":{"id":"turn","status":"completed"}}}),
        )?;
        assert!(!s.done && s.fast_control.is_none());
        let last = mock.last();
        if last["method"] == "turn/settings/update" {
            mock.input
                .borrow_mut()
                .push_back(json!({"id":last["id"],"result":{"status":"applied"}}));
        } else {
            assert_eq!(sink.next, Some(true));
        }
        s.crew.clear();
        mock.input.borrow_mut().extend([
            json!({"method":"thread/settings/updated","params":{"threadId":"thread",
                "threadSettings":{"model":"m","serviceTier":"priority"}}}),
            json!({"id":s.serial+1,"result":{"turn":{"id":"second"}}}),
        ]);
        s.codex_forward(&mut sink)?;
        assert_eq!(mock.last()["method"], "turn/start");
        assert_eq!(mock.last()["params"]["serviceTier"], "priority");
        assert_eq!(sink.applied, [false, true]);
        assert_eq!((s.calls, s.steers), (2, 0));
    }
    Ok(())
}

#[test]
fn claude_merges_the_flag_overlay_and_preserves_streaming_resume_and_effort() {
    for (native, enabled, expected) in [
        (true, Some(true), json!({"fastMode":true,"ultracode":true})),
        (false, Some(false), json!({"fastMode":false})),
        (true, None, json!({"fastMode":false,"ultracode":true})),
        (false, None, json!({"fastMode":false})),
    ] {
        let mut opts = options(true);
        opts.native = native;
        opts.fast = enabled;
        let mut command = std::process::Command::new("fixture");
        claude::arguments(&mut command, &opts);
        let args: Vec<_> = command.get_args().map(|s| s.to_str().unwrap()).collect();
        let values = |flag| {
            args.windows(2)
                .filter(|a| a[0] == flag)
                .map(|a| a[1])
                .collect::<Vec<_>>()
        };
        // Other workspace members can enable serde_json's preserve_order.
        let settings = values("--settings");
        assert_eq!(settings.len(), 1);
        assert_eq!(
            serde_json::from_str::<Value>(settings[0]).unwrap(),
            expected
        );
        assert_eq!(values("--model"), ["m"]);
        assert_eq!(values("--resume"), ["thread"]);
        assert_eq!(values("--effort"), ["high"]);
        for flag in ["--input-format", "--output-format"] {
            assert_eq!(values(flag), ["stream-json"]);
        }
    }
}

#[test]
fn claude_fork_cannot_inherit_fast_and_probes_do_not_override_it() {
    let settings = |mut opts: Options| {
        opts.restrict(&capabilities("Claude"));
        let mut command = std::process::Command::new("fixture");
        claude::arguments(&mut command, &opts);
        let args: Vec<_> = command.get_args().map(|s| s.to_str().unwrap()).collect();
        if opts.fork {
            assert!(args.contains(&"--fork-session") && opts.fast.is_none());
        }
        args.windows(2)
            .filter(|p| p[0] == "--settings")
            .map(|p| serde_json::from_str::<Value>(p[1]).unwrap())
            .collect::<Vec<_>>()
    };
    let mut fork = options(true);
    fork.fork = true;
    assert_eq!(settings(fork), [json!({"fastMode":false})]);
    assert!(settings(Options::default()).is_empty());
    assert_eq!(
        settings(Options {
            idle: true,
            ..Default::default()
        }),
        [json!({"disableAllHooks":true})]
    );
}

fn claude_catalog() -> Value {
    json!({"models":[{"value":"m","resolvedModel":"canonical","supportsFastMode":true,"supportedEffortLevels":["high"]},
        {"value":"fast","supportsFastMode":false},{"value":"opus"},{"value":"fake","supportsFastMode":"true"}]})
}
fn claude_init(state: &str, version: &str) -> Value {
    json!({"type":"system","subtype":"init","session_id":"thread","model":"canonical",
        "claude_code_version":version,"fast_mode_state":state})
}
fn claude_speed(speed: &str) -> Value {
    json!({"type":"stream_event","session_id":"thread","event":{"type":"message_start",
        "message":{"usage":{"speed":speed}}}})
}

#[test]
fn claude_checks_model_support_and_publishes_actual_state_after_learning_the_session() -> Result<()>
{
    let mock = Mock::default();
    for (reason, eligible) in [
        ("sdk_opt_in_required", true),
        ("extra_usage_disabled", false),
    ] {
        let mut s = mock.connect("Claude");
        let mut data = claude_catalog();
        data["fast_mode_disabled_reason"] = json!(reason);
        s.claude_models(&data)?;
        assert_eq!(s.fast_models.contains("m"), eligible);
        assert_eq!(s.fast_models.len(), usize::from(eligible));
    }
    let mut opts = options(true);
    opts.session.clear();
    let mut s = Session::connected("Claude", Path::new("."), opts, Box::new(mock.clone()));
    let mut data = claude_catalog();
    data["fast_mode_state"] = json!("on");
    s.claude_models(&data)?;
    assert!(s.fast_applied.is_none());
    let mut blocked = claude_init("on", "2.1.354");
    blocked["fast_mode_disabled_reason"] = json!("extra_usage_disabled");
    mock.input.borrow_mut().extend([
        blocked,
        claude_init("on", "2.1.354"),
        json!({"type":"result","session_id":"thread","subtype":"success",
            "fast_mode_state":"cooldown","result":"ok"}),
    ]);
    let mut sink = Changes::default();
    assert_eq!(s.prompt("original", &mut sink)?, "ok");
    assert_eq!(sink.applied, [false, true, false]);
    assert_eq!(sink.state, FastState::Cooldown);
    assert_eq!(mock.output.borrow().len(), 1);
    Ok(())
}

#[test]
fn claude_rechecks_cached_support_before_submitting_any_prompt() -> Result<()> {
    for success in [true, false] {
        let mock = Mock::default();
        let mut s = Session::connected(
            "Claude",
            Path::new("."),
            options(true),
            Box::new(mock.clone()),
        );
        let data =
            json!({"models":[{"value":"m","resolvedModel":"canonical"}],"fast_mode_state":"on"});
        s.claude_models(&data)?;
        mock.input
            .borrow_mut()
            .push_back(json!({"type":"control_response","response":{
            "request_id":"normal-speed","subtype":if success { "success" } else { "error" }}}));
        assert_eq!(s.claude_check_fast(&data, &mut ()).is_ok(), success);
        assert_eq!(
            mock.last()["request"],
            json!({"subtype":"apply_flag_settings","settings":{"fastMode":false}})
        );
        assert!(s.fast_models.is_empty() && s.fast_applied.is_none());
        assert_eq!(s.calls, 0);
    }
    Ok(())
}

#[test]
fn claude_resumed_turn_rejects_other_models_and_expires_state_and_controls() -> Result<()> {
    for resolved in [Some("canonical"), None] {
        let mock = Mock::default();
        let mut s = Session::connected(
            "Claude",
            Path::new("."),
            options(true),
            Box::new(mock.clone()),
        );
        let mut data = claude_catalog();
        data["models"][0]["resolvedModel"] = json!(resolved);
        data["fast_mode_state"] = json!("on");
        s.claude_models(&data)?;
        let mut sink = Changes::default();
        s.started = true;
        s.publish_fast(&mut sink)?;
        assert!(sink.applied.is_empty());
        let mut good = claude_init("on", "2.1.354");
        good["model"] = json!(resolved.unwrap_or("m"));
        let mut bad = good.clone();
        bad["model"] = json!("different");
        sink.state = FastState::Applied(true); // prior DB observation on --resume
        mock.event(&mut s, &mut sink, bad.clone())?;
        assert_eq!(sink.state, FastState::Unknown);
        mock.event(&mut s, &mut sink, claude_speed("fast"))?;
        assert!(sink.applied.is_empty() && s.fast_control.is_none());
        mock.event(&mut s, &mut sink, good.clone())?;
        assert_eq!(sink.state, FastState::Applied(true));
        sink.next = Some(false);
        mock.event(&mut s, &mut sink, claude_speed("fast"))?;
        let id = mock.last()["request_id"].clone();
        mock.event(&mut s, &mut sink, bad)?;
        assert_eq!(sink.state, FastState::Unknown);
        mock.event(
            &mut s,
            &mut sink,
            json!({"type":"control_response","response":{
            "request_id":id,"subtype":"success"}}),
        )?;
        mock.event(&mut s, &mut sink, claude_speed("fast"))?;
        s.outbox.insert("queued".into(), 1);
        mock.event(
            &mut s,
            &mut sink,
            json!({"type":"result","session_id":"thread",
            "subtype":"success","result":"done","fast_mode_state":"on"}),
        )?;
        assert_eq!(sink.state, FastState::Unknown);
        assert!(s.fast_control.is_none());
        mock.event(&mut s, &mut sink, good.clone())?;
        assert_eq!(sink.applied, [true, true]);
        good.as_object_mut().unwrap().remove("fast_mode_state");
        mock.event(&mut s, &mut sink, good)?;
        assert_eq!(sink.state, FastState::Unknown);
    }
    Ok(())
}

#[test]
fn claude_cooldown_survives_standard_usage_and_clears_on_provider_evidence() -> Result<()> {
    let mock = Mock::default();
    let mut s = Session::connected(
        "Claude",
        Path::new("."),
        options(true),
        Box::new(mock.clone()),
    );
    s.claude_models(&claude_catalog())?;
    s.started = true;
    let mut sink = Changes::default();
    let init = |state| claude_init(state, "2.1.354");
    mock.event(&mut s, &mut sink, init("off"))?;
    assert_eq!(sink.state, FastState::Applied(false));
    mock.event(&mut s, &mut sink, init("cooldown"))?;
    mock.event(&mut s, &mut sink, claude_speed("standard"))?;
    assert_eq!(sink.state, FastState::Cooldown);
    mock.event(&mut s, &mut sink, claude_speed("fast"))?;
    assert_eq!(sink.state, FastState::Applied(true));
    mock.event(&mut s, &mut sink, init("cooldown"))?;
    mock.event(&mut s, &mut sink, init("off"))?;
    assert_eq!(sink.state, FastState::Applied(false));
    mock.event(&mut s, &mut sink, init("cooldown"))?;
    mock.event(&mut s, &mut sink, init("on"))?;
    assert_eq!(sink.state, FastState::Applied(true));
    Ok(())
}

#[test]
fn claude_older_or_unknown_versions_defer_changes_without_extra_messages() -> Result<()> {
    for (state, version) in [
        ("off", "2.1.353"),
        ("on", "2.1.353"),
        ("on", ""),
        ("on", "invalid"),
    ] {
        let mock = Mock::default();
        let mut s = Session::connected(
            "Claude",
            Path::new("."),
            options(state == "on"),
            Box::new(mock.clone()),
        );
        s.claude_models(&claude_catalog())?;
        let mut sink = Changes {
            next: Some(state == "off"),
            ..Default::default()
        };
        mock.input.borrow_mut().extend([
            claude_init(state, version),
            json!({"type":"result","session_id":"thread","subtype":"success","result":"done"}),
        ]);
        s.prompt("original", &mut sink)?;
        assert_eq!(sink.next, Some(state == "off"));
        assert_eq!(sink.applied, [state == "on"]);
        assert_eq!(
            mock.output.borrow().as_slice(),
            &[json!({"type":"user","message":{"role":"user","content":"original"}})]
        );
    }
    Ok(())
}

#[test]
fn claude_enabling_mid_turn_waits_for_the_next_init_even_after_success() -> Result<()> {
    let mock = Mock::default();
    let mut s = Session::connected(
        "Claude",
        Path::new("."),
        options(false),
        Box::new(mock.clone()),
    );
    s.claude_models(&claude_catalog())?;
    s.started = true;
    s.claude_submit("original")?;
    let mut sink = Changes::default();
    let mut init = claude_init("off", "2.1.354");
    init["fast_mode_disabled_reason"] = json!("sdk_opt_in_required");
    mock.event(&mut s, &mut sink, init)?;
    sink.next = Some(true);
    mock.event(&mut s, &mut sink, claude_speed("standard"))?;
    let request = mock.last();
    assert_eq!(
        request["request"],
        json!({"subtype":"apply_flag_settings","settings":{"fastMode":true}})
    );
    mock.event(&mut s,&mut sink,json!({"type":"control_response","response":{
        "request_id":request["request_id"],"subtype":"success","response":{"fast_mode_state":"on"}}}))?;
    // A queued note can keep the stream open across results.
    s.outbox.insert("note".into(), 1);
    mock.event(
        &mut s,
        &mut sink,
        json!({"type":"result","session_id":"thread",
        "subtype":"success","result":"done","fast_mode_state":"on"}),
    )?;
    assert!(!s.done);
    assert_eq!(sink.applied, [false]);
    mock.event(&mut s, &mut sink, claude_init("on", "2.1.354"))?;
    assert_eq!(sink.applied, [false, true]);
    assert_eq!((s.calls, s.steers), (1, 0));
    assert_eq!(mock.output.borrow().len(), 2);
    Ok(())
}

#[test]
fn claude_live_off_waits_for_the_next_model_call_and_ignores_unrelated_replies() -> Result<()> {
    for accepted in [true, false] {
        let mock = Mock::default();
        let mut s = Session::connected(
            "Claude",
            Path::new("."),
            options(true),
            Box::new(mock.clone()),
        );
        s.claude_models(&claude_catalog())?;
        s.started = true;
        s.claude_submit("original")?;
        let mut sink = Changes::default();
        mock.event(&mut s, &mut sink, claude_init("on", "2.1.354"))?;
        sink.next = Some(false);
        mock.event(&mut s, &mut sink, claude_speed("fast"))?;
        let request = mock.last();
        assert_eq!(request["type"], "control_request");
        assert_eq!(
            request["request"],
            json!({"subtype":"apply_flag_settings","settings":{"fastMode":false}})
        );
        let mut response = json!({"type":"control_response","session_id":"other",
            "response":{"request_id":request["request_id"],"subtype":"success",
                "response":{"fast_mode_state":"off"}}});
        mock.event(&mut s, &mut sink, response.clone())?;
        response["session_id"] = json!("thread");
        response["response"]["response"] = json!({});
        if !accepted {
            response["response"]["subtype"] = json!("error");
        }
        mock.event(&mut s, &mut sink, response)?;
        let mut child = claude_speed("standard");
        child["parent_tool_use_id"] = json!("child");
        mock.event(&mut s, &mut sink, child)?;
        assert_eq!(sink.applied, [true]);
        assert_eq!(s.fast_control.is_some(), accepted);
        if accepted {
            mock.event(&mut s, &mut sink, claude_speed("standard"))?;
            assert_eq!(sink.applied, [true, false]);
            sink.next = Some(true);
            mock.event(&mut s, &mut sink, claude_speed("standard"))?;
            assert_eq!(mock.last()["request"]["settings"], json!({"fastMode":true}));
        }
        mock.event(
            &mut s,
            &mut sink,
            json!({"type":"result","session_id":"thread",
            "subtype":"success","result":"done"}),
        )?;
        assert!(s.done);
        assert_eq!((s.calls, s.steers), (1, 0));
        assert_eq!(mock.output.borrow().len(), 2 + usize::from(accepted));
    }
    Ok(())
}

#[test]
fn acp_never_substitutes_a_model_effort_or_plan_for_fast() -> Result<()> {
    for agent in ["Agy", "Grok"] {
        let mock = Mock::default();
        let mut opts = options(true);
        opts.profile = json!({"model":"m"});
        let mut s = Session::connected(agent, Path::new("."), opts, Box::new(mock.clone()));
        *mock.proof.borrow_mut() = Some(agent);
        for (i,result) in [
            json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true}}),
            json!({"sessionId":"thread","modes":{"availableModes":[{"id":"plan"},{"id":"fast"}]},
                "configOptions":[{"id":"model","category":"model","options":[{"value":"m"},{"value":"m-fast"}]},
                    {"id":"effort","category":"thought_level","options":[{"value":"fast"}]}]}),
            json!({}),
        ].into_iter().enumerate() {
            mock.input.borrow_mut().push_back(json!({"jsonrpc":"2.0","id":i+1,"result":result}));
        }
        s.start(&Value::Null, &mut ())?;
        assert!(s.fast_models.is_empty() && s.fast_control.is_none() && s.opts.fast.is_none());
        assert_eq!(mock.output.borrow().len(), 3);
        assert_eq!(
            mock.last()["params"],
            json!({"sessionId":"thread","configId":"model","value":"m"})
        );
    }
    Ok(())
}

#[test]
fn codex_late_control_reply_after_turn_completed_is_ignored() -> Result<()> {
    let mock = Mock::default();
    let mut s = mock.open_codex(options(false), catalog(), json!("default"), features(true))?;
    let mut sink = Changes::default();
    mock.begin_codex(&mut s, &mut sink)?;
    sink.next = Some(true);
    mock.event(&mut s, &mut sink, progress())?;
    let request = mock.last();
    assert_eq!(request["method"], "turn/settings/update");
    mock.event(
        &mut s,
        &mut sink,
        json!({"method":"turn/completed","params":{
        "threadId":"thread","turn":{"id":"turn","status":"completed"}}}),
    )?;
    assert!(s.done && s.fast_control.is_none());
    let late = json!({"id":request["id"],"result":{"status":"applied"}});
    assert!(s.codex_fast_reply(&late, &mut sink)?);
    s.publish_fast(&mut sink)?;
    assert_eq!(sink.applied, [false]);
    assert!(s.fast_control.is_none());
    Ok(())
}

#[test]
fn claude_cooldown_init_and_late_control_reply_after_result() -> Result<()> {
    let mock = Mock::default();
    let mut s = Session::connected(
        "Claude",
        Path::new("."),
        options(true),
        Box::new(mock.clone()),
    );
    s.claude_models(&claude_catalog())?;
    s.started = true;
    s.claude_submit("original")?;
    let mut sink = Changes::default();
    mock.event(&mut s, &mut sink, claude_init("cooldown", "2.1.354"))?;
    assert_eq!(sink.applied, [false]);
    assert!(s.fast_control.is_some());
    sink.next = Some(false);
    mock.event(&mut s, &mut sink, claude_speed("standard"))?;
    let request = mock.last();
    assert_eq!(
        request["request"],
        json!({"subtype":"apply_flag_settings","settings":{"fastMode":false}})
    );
    mock.event(
        &mut s,
        &mut sink,
        json!({"type":"result","session_id":"thread","subtype":"success","result":"done"}),
    )?;
    assert!(s.done && s.fast_control.is_none());
    mock.event(
        &mut s,
        &mut sink,
        json!({
            "type":"control_response",
            "session_id":"thread",
            "response":{"request_id":request["request_id"],"subtype":"success","response":{"fast_mode_state":"on"}}
        }),
    )?;
    assert_eq!(sink.applied, [false]);
    assert!(s.fast_control.is_none());
    Ok(())
}
