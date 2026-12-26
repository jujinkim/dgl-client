use super::*;
use crate::connection::{Connection, Phase};
use russh::{
    ChannelId, Pty,
    server::{self, Server as _},
};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::{
    sync::watch,
    task::JoinHandle,
    time::{Instant, timeout},
};

// All keys and peers are generated locally. No sshd, tmux, user credentials or network
// outside loopback is involved. A blocked callback models a peer that stops reading.
#[derive(Clone)]
struct Peer {
    number: usize,
    connections: Arc<AtomicUsize>,
    authentications: Arc<AtomicUsize>,
    received: Arc<Mutex<Vec<(usize, Vec<u8>)>>>,
    windows: Arc<std::sync::atomic::AtomicBool>,
    stall: bool,
    hold_open: bool,
    stopped: watch::Receiver<bool>,
}

impl server::Server for Peer {
    type Handler = Self;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        let mut peer = self.clone();
        peer.number = self.connections.fetch_add(1, Ordering::SeqCst);
        peer
    }
}

impl server::Handler for Peer {
    type Error = russh::Error;
    async fn auth_password(
        &mut self,
        _: &str,
        password: &str,
    ) -> std::result::Result<server::Auth, Self::Error> {
        self.authentications.fetch_add(1, Ordering::SeqCst);
        match password {
            "drop-first" if self.number == 0 => Err(russh::Error::Disconnect),
            "reject" => Ok(server::Auth::reject()),
            _ => Ok(server::Auth::Accept),
        }
    }
    async fn channel_open_session(
        &mut self,
        _: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> std::result::Result<(), Self::Error> {
        if self.hold_open {
            let _ = self.stopped.changed().await;
        } else {
            reply.accept().await;
        }
        Ok(())
    }
    async fn exec_request(
        &mut self,
        ch: ChannelId,
        command: &[u8],
        s: &mut server::Session,
    ) -> std::result::Result<(), Self::Error> {
        if self.windows.load(Ordering::SeqCst) && command.starts_with(b"powershell.exe ") {
            let encoded = command.split(|c| *c == b' ').next_back().unwrap();
            let bytes = STANDARD.decode(encoded).unwrap();
            let script = String::from_utf16(
                &bytes
                    .chunks_exact(2)
                    .map(|p| u16::from_le_bytes([p[0], p[1]]))
                    .collect::<Vec<_>>(),
            )
            .unwrap();
            // Decode argv independently of how the client quotes the PowerShell source.
            let output: &[u8] = if script.contains("Get-Command psmux.exe") {
                b"DGL_WINDOWS=C:\\Program Files\\psmux.exe\r\n".as_slice()
            } else if script.contains("Set-Location -LiteralPath") {
                assert!(script.contains(&ps_string(r"C:\Users\me\work #'space")));
                b""
            } else {
                let arg = script
                    .split_once("$p.Arguments=")
                    .unwrap()
                    .1
                    .split('\'')
                    .nth(1)
                    .unwrap();
                let argv = String::from_utf8(STANDARD.decode(arg).unwrap()).unwrap();
                if argv == "\"-V\"" {
                    b"tmux 3.4.0\r\npsmux 3.4.0 (fixture)\r\n"
                } else if argv == r#""new-session" "-d" "-swork #" "-c" "C:\Users\me\work #'space""# {
                    b""
                } else if argv == r##""display-message" "-p" "-t" "$2" "#{pane_current_path}""## {
                    b"C:\\Users\\me\\work #'space\r\n"
                } else if argv.starts_with("\"list-sessions\"") {
                    b"$1|first|0\r\n$2|second|0\r\n"
                } else if argv == "\"-CC\" \"attach-session\" \"-t\" \"$2\"" {
                    assert!(script.contains(&ps_string("second")));
                    s.channel_success(ch)?;
                    s.data(ch, b"\x1bP1000p%session-changed $2 second\n".to_vec())?;
                    return Ok(());
                } else {
                    panic!("unexpected Windows multiplex command: {argv}")
                }
            };
            s.channel_success(ch)?;
            s.data(ch, output.to_vec())?;
            s.exit_status_request(ch, 0)?;
            s.eof(ch)?;
            return s.close(ch);
        }
        // No tmux: Connection proceeds to its ordinary shell path.
        s.channel_success(ch)?;
        s.exit_status_request(ch, 127)?;
        s.eof(ch)?;
        s.close(ch)?;
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    async fn pty_request(
        &mut self,
        ch: ChannelId,
        _: &str,
        _: u32,
        _: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        s: &mut server::Session,
    ) -> std::result::Result<(), Self::Error> {
        s.channel_success(ch)
    }
    async fn shell_request(
        &mut self,
        ch: ChannelId,
        s: &mut server::Session,
    ) -> std::result::Result<(), Self::Error> {
        s.channel_success(ch)
    }
    async fn data(
        &mut self,
        _: ChannelId,
        bytes: &[u8],
        _: &mut server::Session,
    ) -> std::result::Result<(), Self::Error> {
        self.received
            .lock()
            .unwrap()
            .push((self.number, bytes.to_vec()));
        if self.stall && self.number == 0 {
            let _ = self.stopped.changed().await;
            return Err(russh::Error::Disconnect);
        }
        Ok(())
    }
}

pub(crate) struct Fixture {
    host: HostProfile,
    fingerprint: String,
    peer: Peer,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.send_replace(true);
        self.task.abort();
    }
}
impl Fixture {
    pub(crate) async fn new(window: u32, packet: u32, stall: bool, hold_open: bool) -> Self {
        let key =
            russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519)
                .unwrap();
        let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let socket = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = socket.local_addr().unwrap().port();
        let (stop, stopped) = watch::channel(false);
        let peer = Peer {
            number: 0,
            connections: Arc::default(),
            authentications: Arc::default(),
            received: Arc::default(),
            windows: Arc::default(),
            stall,
            hold_open,
            stopped,
        };
        let mut server = peer.clone();
        let mut config = server::Config::default();
        config.keys = vec![key];
        config.window_size = window;
        config.maximum_packet_size = packet;
        config.auth_rejection_time = Duration::ZERO;
        let task = tokio::spawn(async move {
            server
                .run_on_socket(Arc::new(config), &socket)
                .await
                .unwrap();
        });
        Self {
            host: HostProfile {
                id: "transport-fixture".into(),
                alias: "transport-fixture".into(),
                hostname: "127.0.0.1".into(),
                port,
                username: "fixture".into(),
                auth: AuthKind::Password,
                credential_ref: "fixture".into(),
                favorite: false,
                last_connected: 0,
                last_session: None,
                last_pane: None,
            },
            fingerprint,
            peer,
            stop,
            task,
        }
    }
    pub(crate) async fn connect(&self) -> Ssh {
        connect(
            &self.host,
            &Credential::default(),
            Some(self.fingerprint.clone()),
            Arc::default(),
        )
        .await
        .unwrap()
    }
    pub(crate) fn connection(&self) -> Arc<Connection> {
        Connection::start(
            self.host.clone(),
            Credential::default(),
            Some(self.fingerprint.clone()),
        )
    }
    fn bytes(&self, connection: usize) -> Vec<u8> {
        self.peer
            .received
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| *n == connection)
            .flat_map(|(_, bytes)| bytes.iter().copied())
            .collect()
    }
}

pub(crate) async fn until(mut ready: impl FnMut() -> bool) {
    timeout(Duration::from_secs(5), async {
        while !ready() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("local peer did not reach the expected state");
}

#[tokio::test]
async fn custom_stream_uses_nodelay_and_checks_without_opening_a_session() {
    let fixture = Fixture::new(65536, 16384, false, true).await;
    let ssh = fixture.connect().await;
    assert!(ssh.socket.0.nodelay().unwrap());
    // The peer never accepts a session channel. A working transport still answers.
    let transport = crate::transport::Transport::Ssh(Arc::new(ssh));
    timeout(Duration::from_secs(2), transport.check())
        .await
        .unwrap()
        .unwrap();
    transport.close().await;
}

#[test]
fn path_and_version_share_a_probe_and_ignore_unframed_banners() {
    let frame = "\x1eDGL_TMUX_PATH\x1f/tools 'bin/tmux\x1etmux 3.7c\n\x1eDGL_TMUX_STATUS\x1f0\x1e";
    assert_eq!(
        tmux_probe(&format!("profile banner\n{frame}trailer")),
        Some(("/tools 'bin/tmux", 0, "tmux 3.7c"))
    );
    assert_eq!(
        tmux_probe(&frame.replace("\x1f0", "\x1f126")),
        Some(("/tools 'bin/tmux", 126, "tmux 3.7c"))
    );
    assert!(tmux_probe(&frame.replace("/tools", "tools")).is_none());
    assert!(tmux_probe(&format!("{frame}{frame}")).is_none());
    assert!(tmux_probe(frame.trim_end_matches('\x1e')).is_none());
}

#[tokio::test]
async fn windows_openssh_discovers_psmux_and_reattaches_without_replaying_input() {
    use crate::transport::Transport;
    let fixture = Fixture::new(65536, 16384, false, false).await;
    fixture.peer.windows.store(true, Ordering::SeqCst);
    for attempt in 0..2 {
        let mut ssh = fixture.connect().await;
        assert!(ssh.discover().await.unwrap());
        let transport = Transport::Ssh(Arc::new(ssh));
        assert!(transport.psmux());
        let directory = r"C:\Users\me\work #'space";
        transport.check_directory(directory).await.unwrap();
        transport.create_preset("work #", directory).await.unwrap();
        let (code, path) = transport
            .execute_tmux(&crate::command::Command::session_directory("$2").unwrap())
            .await
            .unwrap();
        assert_eq!(code, 0);
        assert_eq!(String::from_utf8(path).unwrap().trim_end(), directory);
        let mut stream = transport.control("$2", false).await.unwrap();
        let mut framing = crate::local::psmux::Framing::default();
        loop {
            if let Some(ChannelMsg::Data { data }) = stream.wait().await {
                assert_eq!(
                    framing.feed(&data).unwrap(),
                    b"%session-changed $2 second\n"
                );
                break;
            }
        }
        if attempt == 0 {
            stream.write(b"send-keys -H -t %0 41\n").await.unwrap();
            until(|| !fixture.bytes(attempt).is_empty()).await;
        }
        stream.close().await.unwrap();
        transport.close().await;
    }
    assert_eq!(fixture.bytes(0), b"send-keys -H -t %0 41\n");
    assert!(fixture.bytes(1).is_empty());
}

#[test]
fn russh_guard_rejects_nested_certificates_before_recursive_decode() {
    use russh::keys::{PublicKey, key::PublicKeyExt, ssh_key};
    fn field(out: &mut Vec<u8>, bytes: &[u8]) {
        out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        out.extend_from_slice(bytes);
    }
    // Only the first certificate has a plain signing key. ssh-key 0.7 rejects
    // a certificate as the signer even before russh's nesting limit is reached.
    let mut blob = Vec::new();
    field(&mut blob, b"fixture@dgl");
    field(&mut blob, b"key");
    for depth in 1..=64 {
        let mut cert = Vec::new();
        field(&mut cert, b"fixture-cert-v01@dgl");
        field(&mut cert, b"nonce");
        field(&mut cert, b"key");
        cert.extend_from_slice(&1u64.to_be_bytes());
        cert.extend_from_slice(&1u32.to_be_bytes());
        field(&mut cert, b"local-fixture");
        field(&mut cert, b"");
        cert.extend_from_slice(&0u64.to_be_bytes());
        cert.extend_from_slice(&u64::MAX.to_be_bytes());
        for _ in 0..3 {
            field(&mut cert, b"");
        }
        field(&mut cert, &blob);
        let mut signature = Vec::new();
        field(&mut signature, b"fixture@dgl");
        field(&mut signature, b"signature");
        field(&mut cert, &signature);
        blob = cert;
        // Call russh's protected entry point, never ssh-key's direct decoder.
        let result = <PublicKey as PublicKeyExt>::decode(&blob);
        if depth == 1 {
            assert!(result.is_ok(), "plain signing key: {result:?}");
        } else {
            assert!(
                matches!(
                    result,
                    Err(russh::keys::Error::SshKey(
                        ssh_key::Error::CertificateFieldInvalid(
                            ssh_key::certificate::Field::SignatureKey
                        )
                    ))
                ),
                "depth {depth}: {result:?}"
            );
        }
    }
}

#[tokio::test]
async fn zero_maximum_packet_size_is_rejected_during_channel_open() {
    let fixture = Fixture::new(65536, 0, false, false).await;
    let ssh = fixture.connect().await;
    // The outer watchdog is shorter than DGL's timeout: this must be a peer
    // protocol rejection, not the write timeout hiding an unfixed russh parser.
    let result = timeout(Duration::from_secs(2), ssh.handle.channel_open_session())
        .await
        .unwrap();
    assert!(result.is_err());
    assert!(ssh.handle.is_closed());
    ssh.close().await;
}

#[tokio::test]
async fn stalled_channel_open_is_bounded() {
    let fixture = Fixture::new(65536, 16384, false, true).await;
    let ssh = fixture.connect().await;
    let start = Instant::now();
    assert_eq!(
        timeout(Duration::from_secs(18), ssh.shell(Size::default()))
            .await
            .unwrap()
            .err(),
        Some(Error::Network)
    );
    assert!(start.elapsed() >= TRANSPORT_TIMEOUT);
    ssh.abort();
    ssh.close().await;
}

#[tokio::test]
async fn stalled_zero_window_write_times_out_but_normal_write_succeeds() {
    let fixture = Fixture::new(0, 16384, false, false).await;
    let ssh = fixture.connect().await;
    let stream = ssh.shell(Size::default()).await.unwrap();
    let start = Instant::now();
    assert_eq!(
        timeout(Duration::from_secs(18), write(&stream, b"unsent"))
            .await
            .unwrap(),
        Err(Error::Network)
    );
    assert!(start.elapsed() >= TRANSPORT_TIMEOUT);
    assert!(fixture.bytes(0).is_empty());
    ssh.abort();
    ssh.close().await;

    let fixture = Fixture::new(65536, 16384, false, false).await;
    let ssh = fixture.connect().await;
    let stream = ssh.shell(Size::default()).await.unwrap();
    // A quiet terminal is allowed to outlive the active-write deadline.
    tokio::time::pause();
    tokio::time::advance(TRANSPORT_TIMEOUT + Duration::from_secs(1)).await;
    tokio::time::resume();
    write(&stream, b"normal write").await.unwrap();
    until(|| fixture.bytes(0) == b"normal write").await;
    ssh.close().await;
}

#[tokio::test]
async fn partial_input_failure_reconnects_without_replay_and_rejects_old_target() {
    let fixture = Fixture::new(32, 32, true, false).await;
    let c = fixture.connection();
    until(|| c.state().phase == Phase::Shell).await;
    let old = c.target().unwrap();
    let input = c.input(old.clone(), vec![b'x'; 65536]).unwrap();
    until(|| !fixture.bytes(0).is_empty()).await;
    let completion = timeout(Duration::from_secs(18), async {
        loop {
            if let Some(result) = c.completions().into_iter().find(|r| r.request_id == input) {
                break result;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(completion.error, Some(Error::Network));
    let prefix = fixture.bytes(0);
    assert!(!prefix.is_empty() && prefix.len() < 65536);
    until(|| {
        c.state().phase == Phase::Shell
            && c.state().generation.connection > old.generation.connection
    })
    .await;
    assert_eq!(
        c.input(old, b"stale input".to_vec()),
        Err(Error::StaleGeneration)
    );
    let fresh = c.input(c.target().unwrap(), b"fresh".to_vec()).unwrap();
    until(|| fixture.bytes(1) == b"fresh").await;
    until(|| {
        c.completions()
            .iter()
            .any(|r| r.request_id == fresh && r.error.is_none())
    })
    .await;
    assert_eq!(fixture.bytes(0), prefix);
    c.close();
    c.join().await;
}

#[tokio::test]
async fn close_immediately_cancels_a_partly_sent_input() {
    let fixture = Fixture::new(32, 32, true, false).await;
    let c = fixture.connection();
    until(|| c.state().phase == Phase::Shell).await;
    let request = c.input(c.target().unwrap(), vec![b'x'; 65536]).unwrap();
    until(|| !fixture.bytes(0).is_empty()).await;
    c.close();
    timeout(Duration::from_secs(1), c.join()).await.unwrap();
    let results = c.completions();
    assert_eq!(
        results.iter().filter(|r| r.request_id == request).count(),
        1
    );
    assert_eq!(
        results
            .iter()
            .find(|r| r.request_id == request)
            .unwrap()
            .error,
        Some(Error::Cancelled)
    );
    assert_eq!(fixture.peer.connections.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn transport_loss_during_auth_recovers_but_a_rejection_stops() {
    for (password, attempts, phase) in [
        ("drop-first", 2, Phase::Shell),
        ("reject", 1, Phase::Failed),
    ] {
        let fixture = Fixture::new(65536, 16384, false, false).await;
        let c = Connection::start(
            fixture.host.clone(),
            Credential {
                password: password.into(),
                private_key: String::new(),
                passphrase: String::new(),
            },
            Some(fixture.fingerprint.clone()),
        );
        until(|| matches!(c.state().phase, Phase::Shell | Phase::Failed)).await;
        assert_eq!(c.state().phase, phase, "{:?}", c.state().error);
        assert_eq!(
            fixture.peer.authentications.load(Ordering::SeqCst),
            attempts
        );
        if phase == Phase::Failed {
            assert_eq!(c.state().error, Some(Error::Authentication));
            assert_eq!(c.state().retry.attempt, 0);
        }
        c.close();
        c.join().await;
    }
}

#[tokio::test]
async fn host_key_mismatch_blocks_authentication() {
    let fixture = Fixture::new(65536, 16384, false, false).await;
    let observed = Arc::new(Mutex::new(None));
    let result = connect(
        &fixture.host,
        &Credential::default(),
        Some("wrong-fingerprint".into()),
        observed.clone(),
    )
    .await;
    assert_eq!(result.err(), Some(Error::HostKeyChanged));
    assert_eq!(*observed.lock().unwrap(), Some(fixture.fingerprint.clone()));
    assert_eq!(fixture.peer.authentications.load(Ordering::SeqCst), 0);
    fixture.connect().await.close().await;
    assert_eq!(fixture.peer.authentications.load(Ordering::SeqCst), 1);
}

#[cfg(unix)]
#[test]
fn orphan_cleanup_signals_only_old_unlisted_control_clients_of_this_user() {
    use std::{os::unix::fs::PermissionsExt, os::unix::process::ExitStatusExt, process::Command};
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
    let write = |name: &str, text: String| {
        std::fs::write(path(name), text).unwrap();
        std::fs::set_permissions(path(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let uid = Command::new("id").arg("-u").output().unwrap().stdout;
    let uid = String::from_utf8(uid).unwrap().trim().to_owned();
    let tmux = path("tmux it's");
    let attach = format!("{tmux} -u -C attach-session");
    let listed = format!("{tmux} -N -u -C attach-session -t $3");
    let other = (uid.parse::<u32>().unwrap() + 1).to_string();
    // (signalled, parent, user, age, arguments); real processes stand in for the clients.
    let rows = [
        (true, "1", &uid, "01:00", format!("{attach} -t $2")),
        (
            true,
            "1",
            &uid,
            "01:00",
            format!("{tmux} -N -u -C attach-session -t $9"),
        ),
        (
            true,
            "1",
            &uid,
            "30-03:07:31",
            format!("{attach} -f ignore-size -t $12"),
        ),
        (false, "1", &uid, "02:00", listed.clone()),
        (false, "77", &uid, "02:00", format!("{attach} -t $2")),
        (false, "1", &other, "02:00", format!("{attach} -t $2")),
        (false, "1", &uid, "00:59", format!("{attach} -t $2")),
        (false, "1", &uid, "02:00", format!("{attach} -t $2x")),
        (false, "1", &uid, "02:00", format!("{attach} -t name")),
        (false, "1", &uid, "02:00", format!("{attach} -r -t $2")),
        (
            false,
            "1",
            &uid,
            "02:00",
            format!("{tmux} -L x -u -C attach-session -t $2"),
        ),
        (
            false,
            "1",
            &uid,
            "02:00",
            "/other/tmux -u -C attach-session -t $2".into(),
        ),
        (false, "1", &uid, "02:00", format!("sh -c {attach} -t $2")),
        (
            false,
            "1",
            &uid,
            "02:00",
            format!("{tmux} -u new-session -d"),
        ),
    ];
    for listing in ["ok", "fails"] {
        let mut children: Vec<_> = rows
            .iter()
            .map(|_| Command::new("sleep").arg("30").spawn().unwrap())
            .collect();
        let table: String = rows
            .iter()
            .zip(&children)
            .map(|((_, ppid, uid, age, args), c)| {
                format!("  {} {ppid} {uid} {age} {args}\n", c.id())
            })
            .collect();
        std::fs::write(path("table"), table).unwrap();
        write("ps", format!("#!/bin/sh\ncat '{}'\n", path("table")));
        let exit = if listing == "ok" { 0 } else { 1 };
        write(
            "tmux it's",
            format!(
                "#!/bin/sh\necho 999999\necho {}\nexit {exit}\n",
                children[rows.iter().position(|r| r.4 == listed).unwrap()].id()
            ),
        );
        let status = Command::new("/bin/sh")
            .args(["-c", &orphans_script(&tmux).unwrap()])
            .env("PATH", format!("{}:/usr/bin:/bin", dir.path().display()))
            .status()
            .unwrap();
        assert!(status.success());
        std::thread::sleep(Duration::from_millis(200));
        let mut signalled = vec![];
        for child in &mut children {
            signalled.push(child.try_wait().unwrap().map(|s| s.signal()) == Some(Some(15)));
            let _ = child.kill();
            let _ = child.wait();
        }
        let expected: Vec<_> = rows.iter().map(|r| r.0 && listing == "ok").collect();
        assert_eq!(signalled, expected, "client listing {listing}");
    }
}
