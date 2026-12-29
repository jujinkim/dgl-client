//! Grok's ACP extensions carry their own question and plan responses.
use super::*;
const ASK: &str = "_x.ai/ask_user_question";
const EXIT: &str = "_x.ai/exit_plan_mode";

pub(super) fn accepts(method: &str) -> bool {
    matches!(method, ASK | EXIT)
}

impl Session {
    pub(super) fn grok_mode(&mut self, data: &Value, sink: &mut dyn Sink) -> Result<()> {
        let modes = &data["modes"];
        let current = modes.s("currentModeId");
        let mode = if self.opts.proposing {
            if current == "plan"
                || !modes["availableModes"]
                    .list()
                    .iter()
                    .any(|v| v["id"] == "plan")
            {
                // Older servers expose only _meta permission flags.
                return Ok(());
            }
            "plan"
        } else if current == "plan" && !self.opts.read_only {
            "default"
        } else {
            return Ok(());
        };
        self.rpc(
            "session/set_mode",
            json!({"sessionId":self.opts.session,"modeId":mode}),
            sink,
        )?;
        Ok(())
    }

    pub(super) fn grok_request(
        &mut self,
        method: &str,
        p: &Value,
        sink: &mut dyn Sink,
    ) -> Result<Value> {
        identifier(&p["toolCallId"])?;
        require(self.first(method, &p["toolCallId"], p)?, "protocol")?;
        if method == EXIT {
            if self.opts.proposing && nonempty(p.s("planContent")) {
                self.submit_plan(&p["planContent"])?;
            }
            // Neither a tool call nor a user question is an execution grant.
            return Ok(json!({"outcome":"abandoned"}));
        }
        require(matches!(p.s("mode"), "plan" | "default"), "protocol")?;
        let forms = input::forms(p, input::Format::Grok)?;
        let mut response = json!({"outcome":"accepted","answers":{}});
        for form in forms {
            let Some(answer) = self.question(&form, sink)? else {
                return Ok(json!({"outcome":"cancelled"}));
            };
            if answer.selected.is_empty() {
                response["answers"][&form.question] = json!(["Other"]);
                response["annotations"][&form.question] = json!({"notes":answer.text});
            } else {
                response["answers"][&form.question] = json!(form.labels(&answer));
            }
        }
        Ok(response)
    }
}
