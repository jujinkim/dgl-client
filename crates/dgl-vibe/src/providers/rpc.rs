use super::*;

impl Session {
    pub(super) fn receive(&mut self, sink: &mut dyn Sink) -> Result<Option<Value>> {
        loop {
            sink.tick(false)?;
            self.check_hook(false)?;
            self.request_quota(sink)?;
            self.forward(sink)?;
            require(
                self.deadline.is_none_or(|end| Instant::now() < end),
                "timeout",
            )?;
            let Some(m) = self.wire.take()? else { continue };
            if self.acp() {
                require(m["jsonrpc"] == "2.0", "protocol")?;
            }
            if self.reading.is_some() && self.receive_quota(&m, sink)? {
                continue;
            }
            if self.agent == "Codex" && self.codex_fast_reply(&m, sink)? {
                continue;
            }
            if !self.outbox.is_empty() && self.receive_note(&m, sink)? {
                if self.done && self.outbox.is_empty() {
                    return Ok(None);
                }
                continue;
            }
            // Clocks and account news go on when the turn does not.
            if !matches!(m.s("type"), "keep_alive" | "tool_progress")
                && !m.s("method").starts_with("account/")
            {
                sink.pulse(Pulse::Output);
            }
            let identity = if self.agent != "Claude" && m.get("id").is_some() {
                Some((
                    if m.get("method").is_some() {
                        "request"
                    } else {
                        "response"
                    },
                    &m["id"],
                ))
            } else {
                m.get("uuid")
                    .or_else(|| m.get("eventId"))
                    .map(|key| ("event", key))
            };
            if let Some((channel, key)) = identity
                && !self.first(channel, key, &m)?
            {
                continue;
            }
            return Ok(Some(m));
        }
    }

    pub(super) fn rpc(
        &mut self,
        method: &str,
        params: Value,
        sink: &mut dyn Sink,
    ) -> Result<Value> {
        self.serial += 1;
        let serial = self.serial;
        self.send(json!({"id":serial,"method":method,"params":params}))?;
        loop {
            let mut m = self.receive(sink)?.ok_or(Problem("protocol"))?;
            if m.get("method").is_none() {
                require(
                    m["id"] == serial && (m.get("result").is_some() != m.get("error").is_some()),
                    "protocol",
                )?;
                if let Some(error) = m.get("error") {
                    require(error.is_object(), "protocol")?;
                    return Err(self.refusal(method, error));
                }
                require(m["result"].is_object(), "protocol")?;
                return Ok(m["result"].take());
            }
            self.rpc_handle(&m, sink)?;
        }
    }
    fn refusal(&self, method: &str, error: &Value) -> Problem {
        if self.acp() && method == "session/prompt" && acp::limited(error) {
            return Problem("usage_limit");
        }
        if error["code"] == 401
            || (self.acp() && error["code"] == -32000)
            || method == "account/read"
        {
            return Problem("login");
        }
        if matches!(method, "thread/resume" | "session/load") {
            Problem("resume")
        } else {
            Problem("provider")
        }
    }

    pub(super) fn rpc_handle(&mut self, m: &Value, sink: &mut dyn Sink) -> Result<()> {
        let method = m.s("method");
        let empty = json!({});
        let p = m.get("params").unwrap_or(&empty);
        require(
            nonempty(method)
                && p.is_object()
                && m.get("result").is_none()
                && m.get("error").is_none(),
            "protocol",
        )?;
        let known = if self.acp() {
            acp::accepts(self.agent, method)
        } else {
            codex::REQUESTS.contains(&method)
        };
        let Some(id) = m.get("id") else {
            require(!known, "protocol")?;
            return if self.acp() {
                self.acp_notice(method, p, sink)
            } else {
                self.codex_notice(method, p, sink)
            };
        };
        require(self.started, "inactive")?;
        if known {
            let result = if self.acp() {
                self.acp_request(method, p, sink)?
            } else {
                self.codex_request(method, p, sink)?
            };
            self.send(json!({"id":id,"result":result}))
        } else {
            self.send(json!({"id":id,"error":{"code":-32601,"message":"Unsupported"}}))
        }
    }

    fn forward(&mut self, sink: &mut dyn Sink) -> Result<()> {
        if let Some(control) = self.fast_control
            && self.opts.fast.is_some()
            && self.started
            && !self.done
            && !self.opts.session.is_empty()
            && self.hook_deadline.is_none()
            && self.next_fast.is_some_and(|t| Instant::now() >= t)
        {
            self.next_fast = Some(Instant::now() + Duration::from_millis(500));
            if let Some(enabled) = sink.take_fast(&self.opts.session)? {
                // A failed control write must never trigger a prompt fallback.
                control(self, enabled).map_err(|_| Problem("protocol"))?;
            }
        }
        if self.agent == "Codex" {
            self.codex_forward(sink)?;
        }
        if !self.listening || self.hook_deadline.is_some() {
            return Ok(());
        }
        if let Some((seq, text)) = sink.take()? {
            if self.agent == "Claude" {
                let mut n = rand::random::<u128>();
                n = (n & !(0xf_u128 << 76) & !(3_u128 << 62)) | (4_u128 << 76) | (2_u128 << 62);
                let id = format!("{n:032x}");
                let key = format!(
                    "{}-{}-{}-{}-{}",
                    &id[..8],
                    &id[8..12],
                    &id[12..16],
                    &id[16..20],
                    &id[20..]
                );
                self.outbox.insert(key.clone(), seq);
                self.send(
                    json!({"type":"user","uuid":key,"message":{"role":"user","content":text}}),
                )?;
            } else {
                self.codex_steer(seq, &text)?;
            }
        }
        Ok(())
    }

    fn receive_note(&mut self, m: &Value, sink: &mut dyn Sink) -> Result<bool> {
        if self.agent == "Claude" {
            if m["type"] == "user"
                && m.flag("isReplay")
                && let Some(seq) = self.outbox.remove(m.s("uuid"))
            {
                sink.settle(seq, true)?;
                self.deadline = None;
                return Ok(true);
            }
        } else if m.get("method").is_none()
            && let Some(seq) = self.outbox.remove(m.s("id"))
        {
            require(
                m.get("result").is_some() != m.get("error").is_some(),
                "protocol",
            )?;
            let taken = m.get("result").is_some();
            sink.settle(seq, taken)?;
            self.listening &= taken;
            return Ok(true);
        }
        Ok(false)
    }
    pub(super) fn start_meter(&mut self) {
        if self.opts.metered && self.agent != "Agy" {
            self.next_reading = Some(Instant::now());
        }
    }
    fn request_quota(&mut self, sink: &mut dyn Sink) -> Result<()> {
        if self.reading.is_some() || self.next_reading.is_none_or(|t| Instant::now() < t) {
            return Ok(());
        }
        self.next_reading = Some(Instant::now() + Duration::from_secs(120));
        let key = format!("quota-{}", uid());
        self.reading = Some(key.clone());
        sink.pulse(Pulse::Asked);
        if self.agent == "Claude" {
            self.send(json!({"type":"control_request","request_id":key,"request":{"subtype":"get_usage","skip_behaviors":true}}))
        } else {
            self.send(json!({"id":key,"method":if self.agent=="Codex" {codex::QUOTA} else {acp::QUOTA},"params":{}}))
        }
    }
    fn receive_quota(&mut self, m: &Value, sink: &mut dyn Sink) -> Result<bool> {
        let (key, data) = if self.agent == "Claude" {
            let reply = if m["type"] == "control_response" {
                &m["response"]
            } else {
                m
            };
            (reply.s("request_id"), &reply["response"])
        } else {
            (m.s("id"), &m["result"])
        };
        if self.reading.as_deref() != Some(key) || m.get("method").is_some() {
            return Ok(false);
        }
        self.reading = None;
        let limits = match self.agent {
            "Claude" => quota::claude(data),
            "Codex" => self.codex_quota(data),
            _ => quota::grok(data),
        };
        if limits.list().is_empty() {
            self.next_reading = None;
            sink.pulse(Pulse::Unsupported);
        } else {
            sink.pulse(Pulse::Replied);
            sink.limits(&limits)?;
        }
        Ok(true)
    }
    pub(super) fn count(&mut self, spent: Tokens, sink: &mut dyn Sink) -> Result<()> {
        if self.opts.metered && self.spent != spent && spent != Tokens::default() {
            self.spent = spent;
            sink.tokens(spent)?;
        }
        Ok(())
    }
    pub fn read_quota(&mut self) -> Result<Value> {
        self.deadline = Some(Instant::now() + Duration::from_secs(25));
        match self.agent {
            "Claude" => self.claude_quota(),
            "Codex" => {
                self.codex_hello(&mut ())?;
                let data = self.rpc(codex::QUOTA, json!({}), &mut ())?;
                Ok(self.codex_quota(&data))
            }
            _ => {
                self.acp_hello(json!({}), &mut ())?;
                self.acp_quota(&mut ())
            }
        }
    }
}
