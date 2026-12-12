use crate::{
    Error, Result,
    command::{self, Command},
    model::{AuthKind, Credential, HostProfile, Size},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use russh::{
    Channel, ChannelMsg, client,
    keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate},
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
pub type Stream = Channel<client::Msg>;
const TRANSPORT_TIMEOUT: Duration = Duration::from_secs(15);

/// Bound active transport work only; waiting for terminal output may be idle indefinitely.
async fn transport<T>(
    operation: impl std::future::Future<Output = std::result::Result<T, russh::Error>>,
) -> Result<T> {
    tokio::time::timeout(TRANSPORT_TIMEOUT, operation)
        .await
        .map_err(|_| Error::Network)?
        .map_err(|_| Error::Network)
}

/// A timed-out write may have delivered a prefix. The caller must abandon the stream
/// and complete the input as failed, never retry its bytes on a new connection.
pub(crate) async fn write(stream: &Stream, bytes: &[u8]) -> Result<()> {
    transport(stream.data(bytes)).await
}

#[cfg(test)]
pub(crate) mod tests;

pub struct Handler {
    trusted: Option<String>,
    observed: Arc<Mutex<Option<String>>>,
}
impl client::Handler for Handler {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        *self.observed.lock().unwrap() = Some(fingerprint.clone());
        Ok(self.trusted.as_ref() == Some(&fingerprint))
    }
}
struct SocketGuard(std::net::TcpStream);
impl Drop for SocketGuard {
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}
/// Windows OpenSSH may use cmd.exe or PowerShell as its login shell. Only the
/// base64 alphabet crosses that shell; native children inherit the SSH byte streams.
pub(crate) fn powershell(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    format!(
        "powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand {}",
        STANDARD.encode(bytes)
    )
}

pub(crate) fn ps_string(value: &str) -> String {
    // PowerShell recognizes curly quotes as delimiters too. Decode data in memory.
    format!(
        "[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))",
        STANDARD.encode(value.as_bytes())
    )
}

pub(crate) fn windows_process(exe: &str, args: &[String], session: Option<&str>) -> Result<String> {
    if std::iter::once(exe)
        .chain(args.iter().map(String::as_str))
        .chain(session)
        .any(|v| v.chars().any(|c| c == '\0' || c == '\r' || c == '\n'))
    {
        return Err(Error::InvalidArgument);
    }
    let mut argv = String::new();
    for arg in args {
        if !argv.is_empty() {
            argv.push(' ');
        }
        argv.push('"');
        let mut slashes = 0;
        for c in arg.chars() {
            if c == '\\' {
                slashes += 1;
                continue;
            }
            argv.extend(std::iter::repeat_n(
                '\\',
                if c == '"' { 2 * slashes + 1 } else { slashes },
            ));
            slashes = 0;
            argv.push(c);
        }
        argv.extend(std::iter::repeat_n('\\', 2 * slashes));
        argv.push('"');
    }
    let env = session
        .map(|name| {
            format!(
                "$p.EnvironmentVariables['PSMUX_SESSION_NAME']={};",
                ps_string(name)
            )
        })
        .unwrap_or_default();
    Ok(powershell(&format!(
        "$ErrorActionPreference='Stop';$p=New-Object Diagnostics.ProcessStartInfo;$p.UseShellExecute=$false;$p.FileName={};$p.Arguments={};{env}$c=[Diagnostics.Process]::Start($p);$c.WaitForExit();exit $c.ExitCode",
        ps_string(exe),
        ps_string(&argv)
    )))
}

pub struct Ssh {
    socket: SocketGuard,
    pub handle: client::Handle<Handler>,
    pub tmux: Option<String>,
    /// `tmux -V` output of a supported `tmux`.
    pub tmux_version: Option<String>,
    pub diagnostics: Vec<Probe>,
    pub(crate) windows_host: bool,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Probe {
    pub stage: String,
    pub exit_status: Option<u32>,
    pub outcome: String,
    pub path: Option<String>,
    pub version: Option<String>,
}

fn tmux_probe(text: &str) -> Option<(&str, u32, &str)> {
    const PATH: &str = "\x1eDGL_TMUX_PATH\x1f";
    const STATUS: &str = "\x1eDGL_TMUX_STATUS\x1f";
    let (_, frame) = text.split_once(PATH)?;
    let (path, rest) = frame.split_once('\x1e')?;
    if !path.starts_with('/') || command::quote(path).is_err() || frame.contains(PATH) {
        return None;
    }
    let (version, tail) = rest.split_once(STATUS)?;
    let (status, _) = tail.split_once('\x1e')?;
    if tail.contains(STATUS) {
        return None;
    }
    Some((path, status.parse().ok()?, version.trim()))
}

pub async fn connect(
    host: &HostProfile,
    credential: &Credential,
    trusted: Option<String>,
    observed: Arc<Mutex<Option<String>>>,
) -> Result<Ssh> {
    host.validate()?;
    let config = client::Config {
        window_size: 65536,
        maximum_packet_size: 16384,
        channel_buffer_size: 1,
        keepalive_interval: Some(Duration::from_secs(10)),
        keepalive_max: 3,
        ..Default::default()
    };
    let handler = Handler {
        trusted: trusted.clone(),
        observed: observed.clone(),
    };
    let tcp = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::net::TcpStream::connect((host.hostname.as_str(), host.port)),
    )
    .await
    .map_err(|_| Error::Network)?
    .map_err(|_| Error::Network)?;
    // russh's config.nodelay only applies to client::connect. We supply our own
    // stream so that a dead connection can be interrupted through SocketGuard.
    tcp.set_nodelay(true).map_err(|_| Error::Network)?;
    let socket = tcp.into_std().map_err(|_| Error::Network)?;
    let guard = SocketGuard(socket.try_clone().map_err(|_| Error::Network)?);
    let tcp = tokio::net::TcpStream::from_std(socket).map_err(|_| Error::Network)?;
    let result = tokio::time::timeout(
        Duration::from_secs(15),
        client::connect_stream(Arc::new(config), tcp, handler),
    )
    .await
    .map_err(|_| Error::Network)?;
    let mut handle = result.map_err(|_| {
        if let Some(ref key) = *observed.lock().unwrap() {
            if trusted.as_ref() != Some(key) {
                if trusted.is_some() {
                    Error::HostKeyChanged
                } else {
                    Error::HostKeyUnknown
                }
            } else {
                Error::Network
            }
        } else {
            Error::Network
        }
    })?;
    let auth = tokio::time::timeout(TRANSPORT_TIMEOUT, async {
        match host.auth {
            AuthKind::Password => handle
                .authenticate_password(&host.username, &credential.password)
                .await
                .map_err(|_| Error::Network),
            AuthKind::PrivateKey => {
                let key = russh::keys::decode_secret_key(
                    &credential.private_key,
                    if credential.passphrase.is_empty() {
                        None
                    } else {
                        Some(&credential.passphrase)
                    },
                )
                .map_err(|_| Error::Authentication)?;
                // Waiting for server-sig-algs can cost a full second on older peers.
                let alg = if matches!(key.algorithm(), russh::keys::Algorithm::Rsa { .. }) {
                    handle
                        .best_supported_rsa_hash()
                        .await
                        .map_err(|_| Error::Network)?
                        .flatten()
                } else {
                    None
                };
                handle
                    .authenticate_publickey(
                        &host.username,
                        PrivateKeyWithHashAlg::new(Arc::new(key), alg),
                    )
                    .await
                    .map_err(|_| Error::Network)
            }
        }
    })
    .await
    .map_err(|_| Error::Network)??;
    if let client::AuthResult::Failure {
        remaining_methods,
        partial_success,
    } = auth
    {
        // russh also returns an empty auth failure if its reply channel closes.
        // Only a lost transport is retryable. A server rejection, partial auth
        // or explicit SSH disconnect must never start another credential attempt.
        if !partial_success && remaining_methods.is_empty() && handle.is_closed() {
            return match tokio::time::timeout(TRANSPORT_TIMEOUT, handle).await {
                Ok(Err(russh::Error::IO(_) | russh::Error::Disconnect)) => Err(Error::Network),
                _ => Err(Error::Authentication),
            };
        }
        let _ = handle
            .disconnect(russh::Disconnect::ByApplication, "", "en")
            .await;
        return Err(Error::Authentication);
    }
    Ok(Ssh {
        socket: guard,
        handle,
        tmux: None,
        tmux_version: None,
        diagnostics: vec![],
        windows_host: false,
    })
}
impl Ssh {
    pub fn abort(&self) {
        let _ = self.socket.0.shutdown(std::net::Shutdown::Both);
    }
    pub async fn execute(&self, command: &str) -> Result<(u32, Vec<u8>)> {
        self.execute_limited(command, 4 * 1024 * 1024).await
    }
    async fn execute_limited(&self, command: &str, limit: usize) -> Result<(u32, Vec<u8>)> {
        self.execute_output(command, limit, false)
            .await
            .map(|(code, out, _)| (code, out))
    }
    pub(crate) async fn execute_inventory(&self, command: &str) -> Result<Vec<u8>> {
        let (code, out, err) = self.execute_output(command, 4 * 1024 * 1024, true).await?;
        crate::transport::inventory_output(code, out, &err)
    }
    async fn execute_output(
        &self,
        command: &str,
        limit: usize,
        read_stderr: bool,
    ) -> Result<(u32, Vec<u8>, Vec<u8>)> {
        tokio::time::timeout(Duration::from_secs(15), async {
            let mut channel = self.process(command).await?;
            let mut out = Vec::new();
            let mut err = Vec::new();
            let mut exit = None;
            while let Some(m) = channel.wait().await {
                match m {
                    ChannelMsg::Data { data } => {
                        if out.len() + data.len() > limit {
                            // Stop the remote command instead of receiving the rest.
                            let _ = channel.close().await;
                            return Err(Error::Protocol);
                        }
                        out.extend_from_slice(&data);
                    }
                    ChannelMsg::ExtendedData { data, ext: 1 } if read_stderr => {
                        if err.len() + data.len() > limit {
                            let _ = channel.close().await;
                            return Err(Error::Protocol);
                        }
                        err.extend_from_slice(&data);
                    }
                    ChannelMsg::ExitStatus { exit_status } => exit = Some(exit_status),
                    _ => {}
                }
            }
            Ok((exit.ok_or(Error::Network)?, out, err))
        })
        .await
        .map_err(|_| Error::Network)?
    }
    pub async fn execute_tmux_limited(&self, c: &Command, limit: usize) -> Result<(u32, Vec<u8>)> {
        self.execute_limited(
            &c.shell_with_executable(self.tmux.as_deref().ok_or(Error::NotReady)?)?,
            limit,
        )
        .await
    }
    pub async fn execute_tmux(&self, c: &Command) -> Result<(u32, Vec<u8>)> {
        self.execute(&c.shell_with_executable(self.tmux.as_deref().ok_or(Error::NotReady)?)?)
            .await
    }
    pub async fn discover(&mut self) -> Result<bool> {
        // Run -V in the same exec channel as the path probe. Frame both fields so
        // a login banner cannot become part of the executable name or version.
        let print = r#"printf '\036DGL_TMUX_PATH\037%s\036' "$dgl_tmux_path"; "$dgl_tmux_path" -V; printf '\036DGL_TMUX_STATUS\037%d\036' "$?""#;
        let probe = format!(
            "dgl_tmux_path=$(command -v tmux) || exit 127; case \"$dgl_tmux_path\" in /*) ;; *) exit 127 ;; esac; [ -f \"$dgl_tmux_path\" ] && [ -x \"$dgl_tmux_path\" ] || exit 126; {print}"
        );
        let direct = format!("/bin/sh -c {}", command::quote(&probe)?);
        let login = format!(
            "/bin/sh -c {}",
            command::quote(&format!(
                "exec \"${{SHELL:-/bin/sh}}\" -lc {}",
                command::quote(&format!("exec {direct}"))?
            ))?
        );
        let common = format!(
            "/bin/sh -c {}",
            command::quote(&format!(
                "for dgl_tmux_path in /opt/homebrew/bin/tmux /usr/local/bin/tmux /usr/bin/tmux /bin/tmux /opt/local/bin/tmux /home/linuxbrew/.linuxbrew/bin/tmux /run/current-system/sw/bin/tmux /snap/bin/tmux \"$HOME/.local/bin/tmux\" \"$HOME/bin/tmux\" \"$HOME/.linuxbrew/bin/tmux\" \"$HOME/.nix-profile/bin/tmux\"; do if [ -f \"$dgl_tmux_path\" ] && [ -x \"$dgl_tmux_path\" ]; then {print}; exit 0; fi; done; exit 127"
            ))?
        );
        for (stage, command) in [("direct", direct), ("login", login), ("common", common)] {
            let (status, out) =
                match tokio::time::timeout(Duration::from_secs(4), self.execute(&command)).await {
                    Ok(Ok(v)) => v,
                    Ok(Err(e)) => return Err(e),
                    Err(_) => {
                        self.diagnostics.push(Probe {
                            stage: stage.into(),
                            exit_status: None,
                            outcome: "timeout".into(),
                            path: None,
                            version: None,
                        });
                        continue;
                    }
                };
            let text = String::from_utf8_lossy(&out);
            let found = (status == 0).then(|| tmux_probe(&text)).flatten();
            self.diagnostics.push(Probe {
                stage: stage.into(),
                exit_status: Some(status),
                outcome: if found.is_some() {
                    "found"
                } else if status == 127 {
                    "not-found"
                } else if status != 0 {
                    "failed"
                } else {
                    "invalid"
                }
                .into(),
                path: found.map(|(p, _, _)| p.to_owned()),
                version: None,
            });
            if let Some((p, code, version)) = found {
                self.tmux = Some(p.to_string());
                if code == 0 && version.lines().any(|line| line.starts_with("psmux ")) {
                    self.tmux = None;
                    break;
                }
                let supported = code == 0 && command::supports_tmux(version);
                if !supported {
                    self.diagnostics.push(Probe {
                        stage: "version".into(),
                        exit_status: Some(code),
                        outcome: if code != 0 {
                            "failed"
                        } else if !version.starts_with("tmux ") {
                            "invalid"
                        } else {
                            "unsupported"
                        }
                        .into(),
                        path: Some(p.to_string()),
                        version: Some(version.chars().take(128).collect()),
                    });
                }
                if supported {
                    self.tmux_version = Some(version.to_owned());
                }
                return Ok(supported);
            }
        }
        // This fixed probe also identifies Windows when psmux is absent.
        let probe = powershell(
            "[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);$p=(Get-Command psmux.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1).Source;Write-Output ('DGL_WINDOWS='+$p)",
        );
        let (code, out) = self.execute(&probe).await?;
        if code == 0
            && let Some(path) = String::from_utf8_lossy(&out)
                .lines()
                .find_map(|line| line.strip_prefix("DGL_WINDOWS="))
                .map(str::trim)
        {
            self.windows_host = true;
            if !path.is_empty() {
                let cmd = windows_process(path, &["-V".into()], None)?;
                let (code, bytes) = self.execute(&cmd).await?;
                let version = String::from_utf8_lossy(&bytes).trim().to_owned();
                let supported = code == 0 && crate::local::psmux::supported(&version);
                self.diagnostics.push(Probe {
                    stage: "psmux".into(),
                    path: Some(path.into()),
                    version: Some(version.clone()),
                    exit_status: Some(code),
                    outcome: if supported { "found" } else { "unsupported" }.into(),
                });
                if supported {
                    self.tmux = Some(path.into());
                    self.tmux_version = Some(version);
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
    /// Attaches a control client to session `id`. With `ignore_size`, the client's size does
    /// not count while other clients are attached, until `Operation::CountSize`.
    pub async fn control(&self, id: &str, ignore_size: bool) -> Result<Stream> {
        command::target(id, '$')?;
        // `exec` leaves no shell between sshd and the client, so a client that outlives its
        // connection is a child of pid 1, as `end_orphans` expects.
        self.process(&format!(
            "exec {} -N -u -C attach-session{} -t {}",
            command::quote(self.tmux.as_deref().ok_or(Error::NotReady)?)?,
            if ignore_size { " -f ignore-size" } else { "" },
            command::target(id, '$')?
        ))
        .await
    }
    /// Ends control clients left behind by earlier connections. tmux never finishes a control
    /// client whose connection dropped while output to it was pending, so each one would keep
    /// a process here and file descriptors in the tmux server.
    pub async fn end_orphans(&self) -> Result<()> {
        if self.windows_host {
            return Ok(());
        }
        let script = orphans_script(self.tmux.as_deref().ok_or(Error::NotReady)?)?;
        let command = format!("/bin/sh -c '{}'", script.replace('\'', "'\\''"));
        self.execute_limited(&command, 64 * 1024).await.map(|_| ())
    }
    /// A command that keeps running on its own channel; its stdin and stdout are the stream.
    pub async fn process(&self, command: &str) -> Result<Stream> {
        let c = transport(self.handle.channel_open_session()).await?;
        transport(c.exec(true, command)).await?;
        Ok(c)
    }
    pub async fn shell(&self, size: Size) -> Result<Stream> {
        let c = transport(self.handle.channel_open_session()).await?;
        transport(c.request_pty(
            true,
            "xterm-256color",
            size.columns.into(),
            size.rows.into(),
            0,
            0,
            &[],
        ))
        .await?;
        transport(c.request_shell(true)).await?;
        Ok(c)
    }
    pub async fn close(mut self) {
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            self.handle
                .disconnect(russh::Disconnect::ByApplication, "", "en"),
        )
        .await;
        let _ = tokio::time::timeout(Duration::from_secs(2), &mut self.handle).await;
        let _ = self.socket.0.shutdown(std::net::Shutdown::Both);
    }
}
/// Signals only this user's processes that have the exact arguments of `Ssh::control`, whose
/// connection is gone (parent is pid 1), that are at least a minute old, and that the tmux
/// server no longer lists as clients. If any of it cannot be read, nothing is signalled.
/// tmux 3.3a keeps listing such a client, so there it stays.
fn orphans_script(tmux: &str) -> Result<String> {
    Ok(format!(
        r#"dgl_tmux={}
dgl_uid=$(id -u) || exit 0
dgl_ps=$(LC_ALL=C ps -A -ww -o pid= -o ppid= -o uid= -o etime= -o args=) || exit 0
dgl_live=$("$dgl_tmux" -u list-clients -F '#{{client_pid}}') || exit 0
dgl_live=" $(echo $dgl_live) "
printf '%s\n' "$dgl_ps" | while read -r pid ppid uid age args; do
  [ "$ppid" = 1 ] && [ "$uid" = "$dgl_uid" ] || continue
  case $age in 00:[0-9][0-9]) continue ;; *:*) ;; *) continue ;; esac
  id=${{args#"$dgl_tmux -N -u -C attach-session "}}
  [ "$id" != "$args" ] || id=${{args#"$dgl_tmux -u -C attach-session "}}
  [ "$id" != "$args" ] || continue
  id=${{id#-f ignore-size }}
  case $id in '-t $'*) id=${{id#-t ?}} ;; *) continue ;; esac
  case $id in '' | *[!0-9]*) continue ;; esac
  case $pid in '' | *[!0-9]*) continue ;; esac
  case $dgl_live in *" $pid "*) continue ;; esac
  kill -TERM "$pid"
done 2>/dev/null
exit 0"#,
        command::quote(tmux)?
    ))
}
pub fn public_key(credential: &Credential) -> Result<String> {
    russh::keys::decode_secret_key(
        &credential.private_key,
        if credential.passphrase.is_empty() {
            None
        } else {
            Some(&credential.passphrase)
        },
    )
    .map_err(|_| Error::Authentication)?
    .public_key()
    .to_openssh()
    .map_err(|_| Error::Authentication)
}

pub fn generate_key() -> Result<Credential> {
    let key = russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519)
        .map_err(|_| Error::Authentication)?;
    let private_key = key
        .to_openssh(russh::keys::ssh_key::LineEnding::LF)
        .map_err(|_| Error::Authentication)?
        .to_string();
    Ok(Credential {
        password: String::new(),
        private_key,
        passphrase: String::new(),
    })
}
