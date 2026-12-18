//! Actor transport: SSH channels and owned local control clients share the same contract.
use crate::{
    Error, Result,
    command::Command,
    local::{Local, Multiplexer, Process},
    model::Size,
    ssh,
};
use russh::ChannelMsg;
#[derive(Clone)]
pub(crate) enum Transport {
    Ssh(std::sync::Arc<ssh::Ssh>),
    Local(Local),
}
pub(crate) enum Stream {
    Ssh(ssh::Stream),
    Local(Process),
}
impl From<ssh::Stream> for Stream {
    fn from(s: ssh::Stream) -> Self {
        Self::Ssh(s)
    }
}
impl Stream {
    pub async fn wait(&mut self) -> Option<ChannelMsg> {
        match self {
            Self::Ssh(s) => s.wait().await,
            Self::Local(s) => s
                .read()
                .await
                .map(|data| ChannelMsg::Data { data: data.into() }),
        }
    }
    pub async fn close(&self) -> Result<()> {
        match self {
            Self::Ssh(s) => s.close().await.map_err(|_| Error::Network),
            Self::Local(s) => s.close().await,
        }
    }
    pub async fn window_change(
        &self,
        columns: u32,
        rows: u32,
        width: u32,
        height: u32,
    ) -> Result<()> {
        match self {
            Self::Ssh(s) => s
                .window_change(columns, rows, width, height)
                .await
                .map_err(|_| Error::Network),
            Self::Local(_) => Err(Error::NotReady),
        }
    }
    pub async fn write(&self, bytes: &[u8]) -> Result<()> {
        match self {
            Self::Ssh(s) => ssh::write(s, bytes).await,
            Self::Local(s) => s.write(bytes).await,
        }
    }
}
impl Transport {
    pub fn as_ssh(&self) -> Option<&ssh::Ssh> {
        if let Self::Ssh(s) = self {
            Some(s)
        } else {
            None
        }
    }
    pub fn version(&self) -> &str {
        match self {
            Self::Ssh(s) => s.tmux_version.as_deref().unwrap_or(""),
            Self::Local(l) => &l.version,
        }
    }
    pub fn psmux(&self) -> bool {
        match self {
            Self::Local(l) => l.config.multiplexer == Multiplexer::Psmux,
            Self::Ssh(s) => s.windows_host && s.tmux.is_some(),
        }
    }
    pub(crate) async fn execute_args(&self, args: &[String]) -> Result<(u32, Vec<u8>)> {
        match self {
            Self::Local(l) => l.execute_args(args).await,
            Self::Ssh(s) => {
                s.execute(&ssh::windows_process(
                    s.tmux.as_deref().ok_or(Error::NotReady)?,
                    args,
                    None,
                )?)
                .await
            }
        }
    }
    /// Read the complete inventory, retaining diagnostics to distinguish an absent
    /// server from a permissions or command failure with no stdout.
    pub async fn inventory(&self) -> Result<Vec<u8>> {
        if self.psmux() {
            return crate::local::psmux::inventory(self).await;
        }
        let command = Command::inventory();
        match self {
            Self::Ssh(s) => {
                let wire =
                    command.shell_with_executable(s.tmux.as_deref().ok_or(Error::NotReady)?)?;
                s.execute_inventory(&wire).await
            }
            Self::Local(l) => {
                let mut args = command.argv()?;
                args.insert(0, "-u".into());
                l.execute_inventory(&args).await
            }
        }
    }
    pub async fn psmux_sessions(&self, args: &[String]) -> Result<Vec<u8>> {
        match self {
            Self::Local(l) => l.execute_inventory(args).await,
            Self::Ssh(s) => {
                s.execute_inventory(&ssh::windows_process(
                    s.tmux.as_deref().ok_or(Error::NotReady)?,
                    args,
                    None,
                )?)
                .await
            }
        }
    }
    pub async fn execute_tmux(&self, command: &Command) -> Result<(u32, Vec<u8>)> {
        if self.psmux() {
            let mut args = command.argv()?;
            if let Some(i) = args.iter().position(|s| s == "-t")
                && let Some(id) = args.get(i + 1).filter(|s| s.starts_with(['@', '%']))
            {
                let (session, native) = crate::local::psmux::native(id)?;
                args[i + 1] = format!("${session}:{native}");
            }
            return self.execute_args(&args).await;
        }
        match self {
            Self::Ssh(s) => s.execute_tmux(command).await,
            Self::Local(l) => l.execute(command).await,
        }
    }
    /// Like `execute_tmux`, but output over `limit` bytes stops the command with
    /// `Error::Protocol`. Not for psmux.
    pub async fn execute_tmux_limited(
        &self,
        command: &Command,
        limit: usize,
    ) -> Result<(u32, Vec<u8>)> {
        match self {
            Self::Ssh(s) => s.execute_tmux_limited(command, limit).await,
            Self::Local(l) => l.execute_tmux_limited(command, limit).await,
        }
    }
    pub async fn control(&self, session: &str, ignore: bool) -> Result<Stream> {
        if self.psmux() {
            crate::command::target(session, '$')?;
            let cmd = Command::new(&crate::command::Operation::Sessions)?;
            let (code, bytes) = self.execute_args(&cmd.argv()?).await?;
            if code != 0 {
                return Err(Error::MissingSession);
            }
            let rows = bytes
                .split(|b| *b == b'\n')
                .filter(|line| !line.is_empty())
                .map(|line| line.strip_suffix(b"\r").unwrap_or(line).to_vec())
                .collect::<Vec<_>>();
            let sessions = crate::model::sessions(&rows)?;
            let name = &sessions
                .iter()
                .find(|row| row.id == session)
                .ok_or(Error::MissingSession)?
                .name;
            let args = [
                "-CC".into(),
                "attach-session".into(),
                "-t".into(),
                session.into(),
            ];
            return match self {
                Self::Local(l) => Ok(Stream::Local(l.spawn(&args, Some(name)).await?)),
                Self::Ssh(s) => Ok(Stream::Ssh(
                    s.process(&ssh::windows_process(
                        s.tmux.as_deref().ok_or(Error::NotReady)?,
                        &args,
                        Some(name),
                    )?)
                    .await?,
                )),
            };
        }
        match self {
            Self::Ssh(s) => s.control(session, ignore).await.map(Stream::Ssh),
            Self::Local(l) => l.control(session, ignore).await.map(Stream::Local),
        }
    }
    pub async fn shell(&self, size: Size) -> Result<Stream> {
        match self {
            Self::Ssh(s) => s.shell(size).await.map(Stream::Ssh),
            Self::Local(_) => Err(Error::NotReady),
        }
    }
    pub(crate) async fn create_preset(&self, name: &str, directory: &str) -> Result<()> {
        if self.psmux() {
            // psmux parses -s and -c as literal Windows arguments. tmux format escaping
            // would change paths containing '#'. A combined -s also keeps ';' a name.
            let mut args = vec!["new-session".into(), "-d".into(), format!("-s{name}")];
            if !directory.is_empty() {
                args.extend(["-c".into(), directory.into()]);
            }
            self.execute_args(&args).await?;
        } else {
            self.execute_tmux(&Command::preset_session(name, directory)?)
                .await?;
        }
        // The caller always re-lists: a duplicate-name exit can be a successful concurrent open.
        Ok(())
    }
    /// tmux silently falls back to another directory if chdir fails. Check on the target.
    pub async fn check_directory(&self, directory: &str) -> Result<()> {
        if directory.is_empty() {
            return Ok(());
        }
        let accessible = match self {
            Self::Ssh(s) if s.windows_host => {
                let script = format!(
                    "try {{ Set-Location -LiteralPath ({}) -ErrorAction Stop; exit 0 }} catch {{ exit 1 }}",
                    ssh::ps_string(directory)
                );
                s.execute(&ssh::powershell(&script)).await?.0 == 0
            }
            Self::Ssh(_) if !directory.starts_with('/') => false,
            Self::Ssh(s) => {
                let path = crate::command::quote(directory)?;
                s.execute(&format!("cd {path}")).await?.0 == 0
            }
            Self::Local(_) => {
                if !std::path::Path::new(directory).is_absolute() {
                    return Err(Error::InvalidArgument);
                }
                #[cfg(unix)]
                {
                    crate::local::host_command(std::path::Path::new("/bin/sh"))
                        .args(["-c", ":"])
                        .current_dir(directory)
                        .status()
                        .await
                        .is_ok_and(|s| s.success())
                }
                #[cfg(not(unix))]
                {
                    tokio::fs::read_dir(directory).await.is_ok()
                }
            }
        };
        if accessible {
            Ok(())
        } else {
            Err(Error::InvalidArgument)
        }
    }
    pub async fn check(&self) -> Result<()> {
        // A keepalive reply tests the existing transport even if sshd will not open
        // another session. Local has no network hop: the actor checks the mux itself.
        if let Self::Ssh(s) = self {
            s.handle.send_ping().await.map_err(|_| Error::Network)?;
            // russh can also return when the reply sender is dropped at disconnect.
            if s.handle.is_closed() {
                return Err(Error::Network);
            }
        }
        Ok(())
    }
    pub fn abort(&self) {
        if let Self::Ssh(s) = self {
            s.abort();
        }
    }
    pub async fn close(self) {
        if let Self::Ssh(s) = self
            && let Some(s) = std::sync::Arc::into_inner(s)
        {
            s.close().await;
        }
    }
}

/// Both tmux and psmux exit with status 1 when there is no server to list.
pub(crate) fn inventory_output(code: u32, stdout: Vec<u8>, stderr: &[u8]) -> Result<Vec<u8>> {
    if code == 0 {
        return Ok(stdout);
    }
    let message = String::from_utf8_lossy(stderr);
    let message = message.trim();
    if code == 1
        && stdout.is_empty()
        && !message.contains(['\r', '\n'])
        && (message.starts_with("no server running on ")
            || message.starts_with("psmux: no server running on ")
            || message.starts_with("error connecting to ")
                && message.ends_with("(No such file or directory)")
            // An empty server can outlive its last session: list-sessions prints no
            // rows, then list-windows reports that there is no target.
            || matches!(message, "no sessions" | "no server running" | "no current target"))
    {
        Ok(Vec::new())
    } else {
        Err(Error::InvalidArgument)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_failed_inventory_only_means_empty_for_an_absent_server() {
        let read = |code, out: &[u8], err: &[u8]| inventory_output(code, out.to_vec(), err);
        assert_eq!(
            read(1, b"", b"no server running on /tmp/test\n"),
            Ok(vec![])
        );
        let psmux = b"psmux: no server running on C:\\Users\\Test User\\.psmux\r\n";
        assert_eq!(read(1, b"", psmux), Ok(vec![]));
        assert_eq!(
            read(
                1,
                b"",
                b"error connecting to /tmp/test (No such file or directory)"
            ),
            Ok(vec![])
        );
        for (code, out, err) in [
            (1, &b""[..], &b""[..]),
            (1, b"", b"error connecting to /tmp/test (Permission denied)"),
            (127, b"", b"tmux: not found"),
            (1, b"s|$0|work|1", b"no server running on /tmp/test"),
            (1, b"", b"psmux: list-sessions: access denied"),
            (1, b"", b"psmux: no server running on C:\\tmp\rdenied"),
            (1, b"", b"psmux: no server running on C:\\tmp\r\ndenied"),
            (1, b"s|$0|work|1", psmux),
            (2, b"", psmux),
        ] {
            assert_eq!(read(code, out, err), Err(Error::InvalidArgument));
        }
    }
}
