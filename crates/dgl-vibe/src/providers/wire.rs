//! A single headless CLI. All protocol messages flow over private pipes.
//! A bounded reader prevents a CLI waiting for input from blocking stop checks.
use super::*;
use crate::process;
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

// Duplicate keys, even in a nested permission scope, must never be collapsed
// into a different card from the one the CLI acted on.
struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Json;
        impl<'de> Visitor<'de> for Json {
            type Value = Unique;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("unambiguous JSON")
            }
            fn visit_unit<E: de::Error>(self) -> std::result::Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
            fn visit_bool<E: de::Error>(self, b: bool) -> std::result::Result<Unique, E> {
                Ok(Unique(b.into()))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_i64<E: de::Error>(self, n: i64) -> std::result::Result<Unique, E> {
                Ok(Unique(n.into()))
            }
            fn visit_u64<E: de::Error>(self, n: u64) -> std::result::Result<Unique, E> {
                Ok(Unique(n.into()))
            }
            fn visit_f64<E: de::Error>(self, n: f64) -> std::result::Result<Unique, E> {
                if n.is_finite() {
                    Ok(Unique(n.into()))
                } else {
                    Err(E::custom("invalid number"))
                }
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Unique, A::Error> {
                let mut items = Vec::new();
                while let Some(Unique(item)) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Unique(Value::Array(items)))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Unique, A::Error> {
                let mut fields = serde_json::Map::new();
                while let Some((key, Unique(item))) = map.next_entry::<String, Unique>()? {
                    if fields.insert(key, item).is_some() {
                        return Err(de::Error::custom("duplicate key"));
                    }
                }
                Ok(Unique(Value::Object(fields)))
            }
        }
        d.deserialize_any(Json)
    }
}
pub(crate) fn parse(bytes: &[u8]) -> Result<Value> {
    let Unique(message) = serde_json::from_slice(bytes).map_err(|_| Problem("protocol"))?;
    require(message.is_object(), "protocol")?;
    Ok(message)
}

// A CLI that stops reading must not hold a task's writer lease indefinitely.
// A failed or timed-out write is ambiguous. Abort this session, never retry it.
struct Input(mpsc::SyncSender<(Vec<u8>, mpsc::Sender<bool>)>);
impl Input {
    fn new(mut pipe: impl Write + Send + 'static) -> Self {
        let (tx, rx) = mpsc::sync_channel::<(Vec<u8>, mpsc::Sender<bool>)>(1);
        thread::spawn(move || {
            while let Ok((data, receipt)) = rx.recv() {
                let sent = pipe.write_all(&data).and_then(|_| pipe.flush()).is_ok();
                if receipt.send(sent).is_err() || !sent {
                    break;
                }
            }
        });
        Self(tx)
    }
    fn send(&self, mut message: Vec<u8>, timeout: Duration) -> Result<()> {
        message.push(b'\n');
        let (tx, rx) = mpsc::channel();
        self.0
            .try_send((message, tx))
            .map_err(|_| Problem("interrupted"))?;
        require(rx.recv_timeout(timeout) == Ok(true), "interrupted")
    }
}

pub struct Wire {
    child: Child,
    input: Input,
    messages: mpsc::Receiver<Value>,
    failure: Arc<Mutex<Option<Problem>>>,
    proof: PathBuf,
}

impl Wire {
    pub fn new(agent: &str, path: &Path, options: &Options) -> Result<Self> {
        let exe = process::executable(&agent.to_ascii_lowercase()).ok_or(Problem("missing"))?;
        let mut cmd = Command::new(exe);
        cmd.env("PATH", crate::observer::cli_path());
        process::quiet(&mut cmd)
            .current_dir(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .env("DISABLE_AUTOUPDATER", "1")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("CLAUDECODE");
        process::isolate(&mut cmd);
        match agent {
            "Codex" => codex::arguments(&mut cmd, options),
            "Claude" => claude::arguments(&mut cmd, options),
            "Agy" | "Grok" => acp::arguments(&mut cmd, agent, options),
            _ => return Err(Problem("invalid")),
        }
        let probes = ROOT.join("probes");
        private_dir(&probes)?;
        let id = uid();
        let proof = probes.join(&id);
        let challenge = if agent == "Agy" && !options.session.is_empty() {
            "Agy:resume"
        } else {
            agent
        };
        fs::File::create_new(&proof)?.write_all(challenge.as_bytes())?;
        let mut child = cmd.env("DGL_VIBE_CHALLENGE", id).spawn().map_err(|_| {
            let _ = fs::remove_file(&proof);
            Problem("provider")
        })?;
        let input = Input::new(child.stdin.take().unwrap());
        let out = child.stdout.take().unwrap();
        let (tx, messages) = mpsc::sync_channel(128);
        let failure = Arc::new(Mutex::new(None));
        let shared = failure.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(out);
            let mut line = Vec::new();
            let err = loop {
                line.clear();
                match reader
                    .by_ref()
                    .take(4 * 1024 * 1024)
                    .read_until(b'\n', &mut line)
                {
                    Ok(0) => break Problem("interrupted"),
                    Ok(_) if line.ends_with(b"\n") => (),
                    _ => break Problem("protocol"),
                }
                match parse(&line) {
                    Ok(m) => {
                        if tx.send(m).is_err() {
                            return;
                        }
                    }
                    Err(e) => break e,
                }
            };
            *shared.lock().unwrap() = Some(err);
        });
        Ok(Self {
            child,
            input,
            messages,
            failure,
            proof,
        })
    }
}
impl Peer for Wire {
    fn consume(&self, agent: &str) -> Result<bool> {
        let meta = self
            .proof
            .symlink_metadata()
            .map_err(|_| Problem("protocol"))?;
        require(
            !linked(&meta) && meta.is_file() && meta.len() <= 128,
            "protocol",
        )?;
        if fs::read(&self.proof)? != format!("{agent}:active").as_bytes() {
            return Ok(false);
        }
        fs::remove_file(&self.proof)?;
        Ok(true)
    }
    fn check_open(&mut self) -> Result<()> {
        if let Some(e) = *self.failure.lock().unwrap() {
            return Err(e);
        }
        require(self.child.try_wait()?.is_none(), "interrupted")
    }
    fn send(&mut self, m: &Value) -> Result<()> {
        self.input
            .send(serde_json::to_vec(m)?, Duration::from_secs(5))
    }
    fn take(&self) -> Result<Option<Value>> {
        match self.messages.recv_timeout(Duration::from_millis(200)) {
            Ok(m) => Ok(Some(m)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(_) => Err(self.failure.lock().unwrap().unwrap_or(Problem("protocol"))),
        }
    }
}
impl Drop for Wire {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.proof);
        process::terminate(&mut self.child);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_stalled_provider_input_pipe_has_a_deadline() {
        struct Blocked(mpsc::Receiver<()>);
        impl Write for Blocked {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                let _ = self.0.recv();
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (release, blocked) = mpsc::channel();
        let input = Input::new(Blocked(blocked));
        assert_eq!(
            input.send(vec![b'x'; 1024 * 128], Duration::from_millis(20)),
            Err(Problem("interrupted"))
        );
        drop(release);
    }
    #[test]
    fn invalid_numbers_and_ambiguous_scopes_never_reach_an_approval() {
        for raw in [
            r#"{"id":3,"id":4}"#,
            r#"{"p":[{"scope":"one","scope":"all"}]}"#,
            r#"{"v":1e500}"#,
            r#"{"v":NaN}"#,
            "null",
            "[]",
        ] {
            assert_eq!(parse(raw.as_bytes()), Err(Problem("protocol")));
        }
        let raw = json!({"id":3,"p":[false,true,1.5,null,-2,"message"]});
        assert_eq!(parse(raw.to_string().as_bytes()).unwrap(), raw);
    }
}
