use super::*;
use russh_sftp::protocol::{
    Attrs, Data, File, Handle, Name, OpenFlags, SftpHandle, SftpString, Status, StatusCode,
};
use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
};

/// A subsystem-only peer with a home directory and one accessible pane folder.
struct Directories {
    reading: Arc<tokio::sync::Notify>,
}
impl russh_sftp::server::Handler for Directories {
    type Error = StatusCode;
    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }
    async fn realpath(
        &mut self,
        id: u32,
        path: SftpString,
    ) -> std::result::Result<Name, StatusCode> {
        let path = match path.as_bytes() {
            b"." => "/home/test",
            b"/pane" => "/pane",
            _ => return Err(StatusCode::PermissionDenied),
        };
        Ok(Name {
            id,
            files: vec![File::dummy(path)],
        })
    }
    async fn lstat(
        &mut self,
        id: u32,
        _: SftpString,
    ) -> std::result::Result<russh_sftp::protocol::Attrs, StatusCode> {
        Ok(russh_sftp::protocol::Attrs {
            id,
            attrs: FileAttributes {
                permissions: Some(0o100600),
                size: Some(100_000),
                ..FileAttributes::empty()
            },
        })
    }
    async fn open(
        &mut self,
        id: u32,
        path: SftpString,
        _: russh_sftp::protocol::OpenFlags,
        _: FileAttributes,
    ) -> std::result::Result<Handle, StatusCode> {
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }
    async fn read(
        &mut self,
        id: u32,
        _: SftpHandle,
        offset: u64,
        len: u32,
    ) -> std::result::Result<russh_sftp::protocol::Data, StatusCode> {
        if offset > 0 {
            self.reading.notify_one();
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
        Ok(russh_sftp::protocol::Data {
            id,
            // Keep the first chunk smaller than the advertised size, even when
            // the client probes with a large packet. Disconnect on the next read.
            data: vec![0; len.min(32 * 1024) as usize],
        })
    }
    async fn opendir(
        &mut self,
        id: u32,
        path: SftpString,
    ) -> std::result::Result<Handle, StatusCode> {
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }
    async fn readdir(&mut self, _: u32, _: SftpHandle) -> std::result::Result<Name, StatusCode> {
        Err(StatusCode::Eof)
    }
    async fn close(&mut self, id: u32, _: SftpHandle) -> std::result::Result<Status, StatusCode> {
        Ok(Status {
            id,
            status_code: StatusCode::Ok,
            error_message: String::new(),
            language_tag: String::new(),
        })
    }
}
#[tokio::test]
async fn pane_path_and_default_folder_explain_both_fallbacks() {
    let (client, server) = tokio::io::duplex(4096);
    tokio::spawn(russh_sftp::server::run(
        server,
        Directories {
            reading: Default::default(),
        },
    ));
    let remote = SftpSession::new(client).await.unwrap();
    let pane = initial_listing(&remote, Ok("/pane".into())).await.unwrap();
    assert_eq!(pane.path, "/pane");
    assert!(pane.fallback.is_none());
    for path in [Ok("/denied".into()), Err(crate::Error::MissingSession)] {
        let list = initial_listing(&remote, path).await.unwrap();
        assert_eq!(list.path, "/home/test");
        assert!(list.fallback.is_some());
    }
}
#[test]
fn names_cannot_escape_the_destination_or_replace_a_new_arrival() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_str().unwrap();
    for bad in ["..", ".", "/absolute", "a/b", ""] {
        assert!(child_path(dir, bad).is_err());
        assert!(LocalPaths.create_file(dir, bad).is_err());
    }
    let part = LocalPaths.create_file(dir, "part").unwrap();
    let existing = LocalPaths.create_file(dir, "result").unwrap();
    fs::write(&existing, b"keep").unwrap();
    assert!(LocalPaths.publish(&part, dir, "result", None).is_err());
    assert_eq!(fs::read(existing).unwrap(), b"keep");
}

struct SubsystemOnly<H> {
    channel: Option<russh::Channel<russh::server::Msg>>,
    handler: Option<H>,
}
impl<H: russh_sftp::server::Handler + Send + 'static> russh::server::Handler for SubsystemOnly<H> {
    type Error = russh::Error;
    async fn auth_password(
        &mut self,
        _: &str,
        _: &str,
    ) -> std::result::Result<russh::server::Auth, Self::Error> {
        Ok(russh::server::Auth::Accept)
    }
    async fn channel_open_session(
        &mut self,
        channel: russh::Channel<russh::server::Msg>,
        reply: russh::server::ChannelOpenHandle,
        _: &mut russh::server::Session,
    ) -> std::result::Result<(), Self::Error> {
        self.channel = Some(channel);
        reply.accept().await;
        Ok(())
    }
    async fn subsystem_request(
        &mut self,
        id: russh::ChannelId,
        name: &str,
        session: &mut russh::server::Session,
    ) -> std::result::Result<(), Self::Error> {
        assert_eq!(name, "sftp");
        session.channel_success(id)?;
        russh_sftp::server::run(
            self.channel.take().unwrap().into_stream(),
            self.handler.take().unwrap(),
        )
        .await;
        Ok(())
    }
    async fn exec_request(
        &mut self,
        _: russh::ChannelId,
        _: &[u8],
        _: &mut russh::server::Session,
    ) -> std::result::Result<(), Self::Error> {
        panic!("host file tabs must not start tmux or a shell")
    }
}
async fn subsystem_browser(
    handler: impl russh_sftp::server::Handler + Send + 'static,
) -> (
    Arc<Browser>,
    tokio::sync::oneshot::Receiver<std::net::TcpStream>,
    tokio::task::JoinHandle<()>,
) {
    let key =
        russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
    let fingerprint = key
        .public_key()
        .fingerprint(russh::keys::HashAlg::Sha256)
        .to_string();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let host = HostProfile {
        id: "test".into(),
        alias: "test".into(),
        hostname: "127.0.0.1".into(),
        port: listener.local_addr().unwrap().port(),
        username: "test".into(),
        auth: Default::default(),
        credential_ref: "test".into(),
        favorite: false,
        last_connected: 0,
        last_session: None,
        last_pane: None,
    };
    let peer = SubsystemOnly {
        channel: None,
        handler: Some(handler),
    };
    let (socket_tx, socket_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let stream = listener.accept().await.unwrap().0.into_std().unwrap();
        socket_tx.send(stream.try_clone().unwrap()).unwrap();
        let config = russh::server::Config {
            keys: vec![key],
            ..Default::default()
        };
        let session = russh::server::run_stream(
            Arc::new(config),
            tokio::net::TcpStream::from_std(stream).unwrap(),
            peer,
        )
        .await
        .unwrap();
        let _ = session.await;
    });
    let browser = Arc::new(Browser::new(
        host,
        Credential::default(),
        Some(fingerprint),
        None,
        None,
    ));
    (browser, socket_rx, server)
}

#[tokio::test]
async fn host_without_tmux_and_disconnect_during_download() {
    let reading = Arc::new(tokio::sync::Notify::new());
    let (browser, socket_rx, server) = subsystem_browser(Directories {
        reading: reading.clone(),
    })
    .await;
    assert_eq!(browser.browse(None).await.unwrap().path, "/home/test");
    let output = tempfile::tempdir().unwrap();
    let job = browser.start(
        Arc::new(LocalPaths),
        CopyRequest {
            upload: false,
            sources: vec!["/file".into()],
            destination: output.path().display().to_string(),
            name: None,
        },
    );
    tokio::time::timeout(Duration::from_secs(10), reading.notified())
        .await
        .unwrap();
    socket_rx
        .await
        .unwrap()
        .shutdown(std::net::Shutdown::Both)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        while !job.progress().done {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(job.progress().error.is_some());
    assert_eq!(fs::read_dir(output.path()).unwrap().count(), 0);
    server.await.unwrap();
}

struct FileFixture {
    root: PathBuf,
    /// Directory handles whose single readdir batch was already returned.
    listed: std::collections::HashSet<Vec<u8>>,
}

impl FileFixture {
    fn new(root: &std::path::Path) -> Self {
        Self {
            root: root.into(),
            listed: Default::default(),
        }
    }
    fn path(&self, path: &[u8]) -> std::result::Result<PathBuf, StatusCode> {
        let path = std::str::from_utf8(path).map_err(|_| StatusCode::Failure)?;
        Ok(self.root.join(path.trim_start_matches('/')))
    }
}

fn fixture_attrs(meta: &fs::Metadata) -> FileAttributes {
    let mut attrs = FileAttributes::empty();
    attrs.permissions = Some(if meta.file_type().is_symlink() {
        0o120777
    } else if meta.is_dir() {
        0o040700
    } else {
        0o100600
    });
    attrs.size = Some(meta.len());
    attrs
}

fn fixture_status(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: String::new(),
        language_tag: String::new(),
    }
}

fn fixture_error(e: std::io::Error) -> StatusCode {
    if e.kind() == std::io::ErrorKind::NotFound {
        StatusCode::NoSuchFile
    } else {
        StatusCode::Failure
    }
}

impl russh_sftp::server::Handler for FileFixture {
    type Error = StatusCode;
    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> std::result::Result<Attrs, StatusCode> {
        let mut attrs = FileAttributes::empty();
        if path.as_bytes() == b"/link" {
            attrs.permissions = Some(0o120777);
        } else {
            let meta = fs::metadata(self.path(path.as_bytes())?).map_err(fixture_error)?;
            attrs.permissions = Some(if meta.is_dir() { 0o040700 } else { 0o100600 });
            attrs.size = Some(meta.len());
        }
        Ok(Attrs { id, attrs })
    }

    async fn open(
        &mut self,
        id: u32,
        path: SftpString,
        flags: OpenFlags,
        _: FileAttributes,
    ) -> std::result::Result<Handle, StatusCode> {
        if flags.contains(OpenFlags::CREATE) {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(self.path(path.as_bytes())?)
                .map_err(fixture_error)?;
        }
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> std::result::Result<Data, StatusCode> {
        let mut file = fs::File::open(self.path(handle.as_bytes())?).map_err(fixture_error)?;
        file.seek(SeekFrom::Start(offset)).map_err(fixture_error)?;
        let mut data = Vec::new();
        file.take(u64::from(len))
            .read_to_end(&mut data)
            .map_err(fixture_error)?;
        if data.is_empty() {
            Err(StatusCode::Eof)
        } else {
            Ok(Data { id, data })
        }
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> std::result::Result<Status, StatusCode> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .open(self.path(handle.as_bytes())?)
            .map_err(fixture_error)?;
        file.seek(SeekFrom::Start(offset)).map_err(fixture_error)?;
        file.write_all(&data).map_err(fixture_error)?;
        Ok(fixture_status(id))
    }

    async fn close(&mut self, id: u32, _: SftpHandle) -> std::result::Result<Status, StatusCode> {
        Ok(fixture_status(id))
    }

    async fn rename(
        &mut self,
        id: u32,
        old: SftpString,
        new: SftpString,
    ) -> std::result::Result<Status, StatusCode> {
        fs::rename(self.path(old.as_bytes())?, self.path(new.as_bytes())?)
            .map_err(fixture_error)?;
        Ok(fixture_status(id))
    }

    async fn remove(
        &mut self,
        id: u32,
        path: SftpString,
    ) -> std::result::Result<Status, StatusCode> {
        fs::remove_file(self.path(path.as_bytes())?).map_err(fixture_error)?;
        Ok(fixture_status(id))
    }

    async fn opendir(
        &mut self,
        id: u32,
        path: SftpString,
    ) -> std::result::Result<Handle, StatusCode> {
        if !fs::symlink_metadata(self.path(path.as_bytes())?)
            .map_err(fixture_error)?
            .is_dir()
        {
            return Err(StatusCode::Failure);
        }
        self.listed.remove(path.as_bytes());
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }

    async fn readdir(
        &mut self,
        id: u32,
        handle: SftpHandle,
    ) -> std::result::Result<Name, StatusCode> {
        if !self.listed.insert(handle.as_bytes().to_vec()) {
            return Err(StatusCode::Eof);
        }
        let mut files = Vec::new();
        for item in fs::read_dir(self.path(handle.as_bytes())?).map_err(fixture_error)? {
            let item = item.map_err(fixture_error)?;
            let meta = fs::symlink_metadata(item.path()).map_err(fixture_error)?;
            let name = item
                .file_name()
                .into_string()
                .map_err(|_| StatusCode::Failure)?;
            files.push(File::new(name, fixture_attrs(&meta)));
        }
        Ok(Name { id, files })
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: SftpString,
        _: FileAttributes,
    ) -> std::result::Result<Status, StatusCode> {
        fs::create_dir(self.path(path.as_bytes())?).map_err(fixture_error)?;
        Ok(fixture_status(id))
    }

    async fn rmdir(
        &mut self,
        id: u32,
        path: SftpString,
    ) -> std::result::Result<Status, StatusCode> {
        fs::remove_dir(self.path(path.as_bytes())?).map_err(fixture_error)?;
        Ok(fixture_status(id))
    }
}

async fn wait_for(job: &Transfer, ready: impl Fn(&Progress) -> bool) -> Progress {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let progress = job.progress();
            if ready(&progress) {
                return progress;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("expected transfer progress")
}

#[tokio::test]
async fn opening_checks_the_confirmed_size_again_and_never_publishes_a_changed_file() {
    let remote = tempfile::tempdir().unwrap();
    let output = tempfile::tempdir().unwrap();
    let (browser, _socket, server) = subsystem_browser(FileFixture::new(remote.path())).await;
    let request = CopyRequest {
        upload: false,
        sources: vec!["/note.txt".into()],
        destination: output.path().to_str().unwrap().into(),
        name: None,
    };
    let source = remote.path().join("note.txt");
    fs::write(&source, b"hello").unwrap();
    for size in [0, 4, 6] {
        let job = browser.start_open(request.clone(), size);
        let done = wait_for(&job, |p| p.done).await;
        assert!(done.error.is_some());
        assert!(done.copied.is_empty());
        assert_eq!(done.bytes, 0);
        assert_eq!(fs::read_dir(output.path()).unwrap().count(), 0);
    }
    let job = browser.start_open(request.clone(), 5);
    let done = wait_for(&job, |p| p.done).await;
    assert_eq!(done.error, None);
    assert_eq!(done.copied, ["note.txt"]);
    let job = browser.start_open(request, 5);
    let pending = wait_for(&job, |p| p.conflict.is_some()).await;
    fs::write(source, b"changed while waiting").unwrap();
    job.overwrite(pending.conflict.as_deref().unwrap());
    let done = wait_for(&job, |p| p.done).await;
    assert!(done.error.is_some());
    assert_eq!(done.bytes, 0);
    assert_eq!(fs::read(output.path().join("note.txt")).unwrap(), b"hello");
    server.abort();
}

#[tokio::test]
async fn editor_saves_preserve_format_and_only_advance_the_successful_revision() {
    let remote = tempfile::tempdir().unwrap();
    let path = remote.path().join("file");
    let raw = "\u{feff}a\r\nb\r\n";
    fs::write(&path, raw).unwrap();
    let (browser, _socket, server) = subsystem_browser(FileFixture::new(remote.path())).await;
    assert!(browser.open_text("/link", 1).await.is_err());
    assert!(browser.open_text("/file", 1).await.is_err());
    assert!(browser.open_text("/file", TEXT_LIMIT + 1).await.is_err());
    // Both transfer slots may be waiting for overwrite prompts behind the editor.
    let _busy: Vec<_> = (0..ACTIVE_TRANSFERS)
        .map(|_| browser.queue.join())
        .collect();
    let (file, saved) = tokio::time::timeout(Duration::from_secs(10), async {
        let file = browser.open_text("/file", raw.len() as u64).await.unwrap();
        assert_eq!(file.text(), "a\nb\n");
        let saved = file.save("한글\nb\n".into()).await.unwrap();
        (file, saved)
    })
    .await
    .expect("editing must not wait for transfer prompts");
    assert_eq!(fs::read_to_string(&path).unwrap(), "\u{feff}한글\r\nb\r\n");
    assert!(matches!(
        file.save("stale".into()).await,
        Err(FilesError::EditConflict)
    ));
    let saved = saved.save("next".into()).await.unwrap();
    fs::write(&path, "\u{feff}peer").unwrap();
    assert!(matches!(
        saved.save("draft".into()).await,
        Err(FilesError::EditConflict)
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "\u{feff}peer");
    fs::remove_file(&path).unwrap();
    assert!(saved.save("draft".into()).await.is_err());
    assert_eq!(fs::read_dir(remote.path()).unwrap().count(), 0);
    server.abort();
}

#[tokio::test]
async fn edits_publish_stable_snapshots_and_protect_server_changes_and_deletions() {
    let remote = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let source = remote.path().join("note.txt");
    let copy = local.path().join("note.txt");
    fs::write(&source, b"hello").unwrap();
    let (browser, socket, server) = subsystem_browser(FileFixture::new(remote.path())).await;
    let job = browser.start_open(
        CopyRequest {
            upload: false,
            sources: vec!["/note.txt".into()],
            destination: local.path().display().to_string(),
            name: None,
        },
        5,
    );
    assert_eq!(wait_for(&job, |p| p.done).await.error, None);
    let opened = job.opened_file().unwrap();
    assert!(opened.connected() && opened.unchanged());
    fs::write(&copy, b"hello").unwrap();
    assert!(opened.snapshot().unwrap().is_none());
    fs::write(&copy, b"first").unwrap();
    let first = opened.snapshot().unwrap().unwrap();
    fs::write(&copy, b"second").unwrap();
    let (request, upload) = first.start();
    assert_eq!(request.destination, "/");
    assert_eq!(wait_for(&upload, |p| p.done).await.error, None);
    assert_eq!(fs::read(&source).unwrap(), b"first");
    let saved = upload.opened_file().unwrap();
    let (_, next) = saved.snapshot().unwrap().unwrap().start();
    assert_eq!(wait_for(&next, |p| p.done).await.error, None);
    assert_eq!(fs::read(&source).unwrap(), b"second");
    let saved = next.opened_file().unwrap();
    assert!(saved.unchanged());
    fs::write(&copy, b"newer").unwrap();
    fs::write(&source, b"remote").unwrap();
    for deleted in [false, true] {
        if deleted {
            fs::remove_file(&source).unwrap();
        }
        let (_, upload) = saved.snapshot().unwrap().unwrap().start();
        assert!(wait_for(&upload, |p| p.done).await.error.is_some());
        assert!(upload.opened_file().is_none());
        if !deleted {
            assert_eq!(fs::read(&source).unwrap(), b"remote");
        }
        assert_eq!(
            fs::read_dir(remote.path()).unwrap().count(),
            usize::from(!deleted)
        );
        assert_eq!(fs::read(&copy).unwrap(), b"newer");
    }
    // A snapshot waiting in the UI must not start a new connection on save.
    let pending = saved.snapshot().unwrap().unwrap();
    socket
        .await
        .unwrap()
        .shutdown(std::net::Shutdown::Both)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while saved.connected() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let (_, disconnected) = pending.start();
    assert!(wait_for(&disconnected, |p| p.done).await.error.is_some());
    assert!(!source.exists());
    #[cfg(unix)]
    {
        fs::remove_file(&copy).unwrap();
        std::os::unix::fs::symlink("/dev/null", &copy).unwrap();
        assert!(matches!(saved.snapshot(), Err(FilesError::SourceType(_))));
    }
    server.abort();
}

#[tokio::test]
async fn regular_files_round_trip_and_overwrite_cancel_then_retry() {
    let remote = tempfile::tempdir().unwrap();
    let (browser, _socket, server) = subsystem_browser(FileFixture::new(remote.path())).await;
    let input = tempfile::tempdir().unwrap();
    let file = input.path().join("a.txt");
    fs::write(&file, b"upload").unwrap();
    let upload = CopyRequest {
        upload: true,
        sources: vec![file.to_str().unwrap().into()],
        destination: "/".into(),
        name: None,
    };
    let job = browser.start(Arc::new(LocalPaths), upload.clone());
    let done = wait_for(&job, |p| p.done).await;
    assert_eq!((done.completed, done.bytes, done.error), (1, 6, None));
    assert_eq!(done.copied, ["a.txt"]);
    assert_eq!(fs::read(remote.path().join("a.txt")).unwrap(), b"upload");

    fs::write(&file, b"retry").unwrap();
    let job = browser.start(Arc::new(LocalPaths), upload.clone());
    let conflict = wait_for(&job, |p| p.conflict.is_some()).await;
    assert_eq!(conflict.conflict.as_deref(), Some("/a.txt"));
    job.cancel();
    assert_eq!(
        wait_for(&job, |p| p.done).await.error.as_deref(),
        Some("Cancelled")
    );
    assert_eq!(fs::read(remote.path().join("a.txt")).unwrap(), b"upload");

    let retry = browser.start(Arc::new(LocalPaths), upload);
    let conflict = wait_for(&retry, |p| p.conflict.is_some()).await;
    retry.overwrite(conflict.conflict.as_deref().unwrap());
    assert!(wait_for(&retry, |p| p.done).await.error.is_none());
    assert_eq!(fs::read(remote.path().join("a.txt")).unwrap(), b"retry");
    assert_eq!(fs::read_dir(remote.path()).unwrap().count(), 1);

    let output = tempfile::tempdir().unwrap();
    let download = CopyRequest {
        upload: false,
        sources: vec!["/a.txt".into()],
        destination: output.path().to_str().unwrap().into(),
        name: None,
    };
    let job = browser.start(Arc::new(LocalPaths), download);
    let done = wait_for(&job, |p| p.done).await;
    assert_eq!((done.completed, done.bytes, done.error), (1, 5, None));
    assert_eq!(fs::read(output.path().join("a.txt")).unwrap(), b"retry");

    fs::write(remote.path().join("b.txt"), b"second").unwrap();
    let both = CopyRequest {
        upload: false,
        sources: vec!["/b.txt".into(), "/a.txt".into()],
        destination: output.path().join("both").to_str().unwrap().into(),
        name: None,
    };
    fs::create_dir(output.path().join("both")).unwrap();
    let done = wait_for(&browser.start(Arc::new(LocalPaths), both), |p| p.done).await;
    assert_eq!((done.completed, done.error), (2, None));
    assert_eq!(
        done.copied,
        ["b.txt", "a.txt"],
        "names follow the request order"
    );
    let item = |name: &str, size| ItemProgress {
        name: name.into(),
        size: Some(size),
        bytes: size,
    };
    assert_eq!(done.files, [item("b.txt", 6), item("a.txt", 5)]);

    let renamed = CopyRequest {
        upload: false,
        sources: vec!["/b.txt".into()],
        destination: output.path().to_str().unwrap().into(),
        name: Some("renamed.txt".into()),
    };
    let done = wait_for(&browser.start(Arc::new(LocalPaths), renamed), |p| p.done).await;
    assert_eq!(done.copied, ["renamed.txt"], "the final name is reported");
    server.abort();
}

#[tokio::test]
async fn mixed_sources_and_file_promises_reject_the_whole_batch_before_writing() {
    let remote = tempfile::tempdir().unwrap();
    let (browser, _socket, server) = subsystem_browser(FileFixture::new(remote.path())).await;
    fs::write(remote.path().join("download.txt"), b"remote").unwrap();
    fs::create_dir(remote.path().join("folder")).unwrap();
    let input = tempfile::tempdir().unwrap();
    fs::write(input.path().join("upload.txt"), b"local").unwrap();
    fs::create_dir(input.path().join("folder")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("upload.txt", input.path().join("link")).unwrap();
    let mut invalid = vec!["folder"];
    if cfg!(unix) {
        invalid.push("link");
    }
    for name in invalid {
        let upload = CopyRequest {
            upload: true,
            sources: ["upload.txt", name]
                .map(|n| input.path().join(n).to_str().unwrap().to_owned())
                .to_vec(),
            destination: "/".into(),
            name: None,
        };
        let job = browser.start(Arc::new(LocalPaths), upload);
        assert_rejected(&job, name).await;
        assert_eq!(fs::read_dir(remote.path()).unwrap().count(), 2);
    }
    let output = tempfile::tempdir().unwrap();
    for source in ["/folder", "/link"] {
        let request = CopyRequest {
            upload: false,
            sources: vec!["/download.txt".into(), source.into()],
            destination: output.path().to_str().unwrap().into(),
            name: None,
        };
        let batch = Arc::new(DownloadBatch::new(request.sources.clone()));
        let promise = CopyRequest {
            sources: vec!["/download.txt".into()],
            name: Some("renamed.txt".into()),
            ..request.clone()
        };
        let job = browser.start(Arc::new(LocalPaths), request);
        let promised =
            browser.start_file_promise(Arc::new(LocalPaths), promise.clone(), batch.clone());
        let retry =
            browser.start_file_promise(Arc::new(LocalPaths), promise, Arc::new(batch.retry()));
        for job in [job, promised, retry] {
            assert_rejected(&job, source).await;
        }
        assert_eq!(fs::read_dir(output.path()).unwrap().count(), 0);
    }
    server.abort();
}

async fn assert_rejected(job: &Transfer, source: &str) {
    let done = wait_for(job, |p| p.done).await;
    assert_eq!((done.completed, done.bytes), (0, 0));
    assert!(done.copied.is_empty());
    assert!(done.error.unwrap().ends_with(source));
}

#[tokio::test]
async fn remove_deletes_files_and_nested_folders_without_following_links() {
    let remote = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("keep.txt"), b"keep").unwrap();
    let (browser, _socket, server) = subsystem_browser(FileFixture::new(remote.path())).await;
    fs::write(remote.path().join("single.txt"), b"one").unwrap();
    fs::write(remote.path().join("other.txt"), b"two").unwrap();
    fs::create_dir_all(remote.path().join("tree/inner/deep")).unwrap();
    fs::create_dir(remote.path().join("tree/empty")).unwrap();
    fs::write(remote.path().join("tree/a.txt"), b"a").unwrap();
    fs::write(remote.path().join("tree/inner/deep/b.txt"), b"b").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), remote.path().join("tree/inner/link")).unwrap();

    for invalid in ["/", "", "relative", "/tree/../other.txt", "//"] {
        assert!(
            matches!(
                browser.remove(&[invalid.into()]).await,
                Err(FilesError::Name(_))
            ),
            "{invalid}"
        );
    }
    browser
        .remove(&["/single.txt".into(), "/tree".into()])
        .await
        .unwrap();
    assert!(!remote.path().join("single.txt").exists());
    assert!(!remote.path().join("tree").exists());
    assert_eq!(fs::read(remote.path().join("other.txt")).unwrap(), b"two");
    assert_eq!(fs::read(outside.path().join("keep.txt")).unwrap(), b"keep");

    assert!(browser.remove(&["/missing".into()]).await.is_err());
    assert_eq!(fs::read(remote.path().join("other.txt")).unwrap(), b"two");
    server.abort();
}

#[test]
fn percents_stay_below_complete_until_the_item_finishes() {
    assert_eq!(percent(0, Some(200)), Some(0));
    assert_eq!(percent(99, Some(200)), Some(49));
    assert_eq!(percent(200, Some(200)), Some(99));
    assert_eq!(percent(500, Some(200)), Some(99));
    assert_eq!(percent(10, None), None);
    assert_eq!(percent(0, Some(0)), Some(0));
    assert_eq!(percent(u64::MAX - 1, Some(u64::MAX)), Some(99));
    let item = ItemProgress {
        name: "a".into(),
        size: None,
        bytes: 3,
    };
    assert_eq!((item.percent(false), item.percent(true)), (None, Some(100)));
}

#[tokio::test]
async fn requests_wait_for_a_slot_in_order_and_drags_skip_the_queue() {
    let remote = tempfile::tempdir().unwrap();
    let (browser, _socket, server) = subsystem_browser(FileFixture::new(remote.path())).await;
    fs::write(remote.path().join("a.txt"), b"remote").unwrap();
    let input = tempfile::tempdir().unwrap();
    let file = input.path().join("a.txt");
    fs::write(&file, b"local").unwrap();
    let upload = CopyRequest {
        upload: true,
        sources: vec![file.to_str().unwrap().into()],
        destination: "/".into(),
        name: None,
    };
    // A conflict prompt keeps its slot until answered, which holds the queue still.
    let start = || browser.start(Arc::new(LocalPaths), upload.clone());
    let first = start();
    wait_for(&first, |p| p.conflict.is_some()).await;
    let second = start();
    wait_for(&second, |p| p.conflict.is_some()).await;
    assert_eq!(ACTIVE_TRANSFERS, 2);
    let third = start();
    let fourth = start();
    assert!(third.progress().queued && fourth.progress().queued);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(third.progress().queued && third.progress().conflict.is_none());

    let now = browser.start_now(Arc::new(LocalPaths), upload.clone());
    assert!(!now.progress().queued);
    wait_for(&now, |p| p.conflict.is_some()).await;

    first.cancel();
    let started = wait_for(&third, |p| p.conflict.is_some()).await;
    assert!(
        !started.queued,
        "the oldest waiting request takes the freed slot"
    );
    assert!(fourth.progress().queued);
    fourth.cancel();
    let cancelled = wait_for(&fourth, |p| p.done).await;
    assert_eq!(
        (cancelled.queued, cancelled.error.as_deref()),
        (false, Some("Cancelled"))
    );

    for job in [&second, &third, &now] {
        job.cancel();
        wait_for(job, |p| p.done).await;
    }
    assert_eq!(fs::read(remote.path().join("a.txt")).unwrap(), b"remote");
    server.abort();
}

#[test]
fn queue_slots_pass_in_join_order_and_survive_requests_that_left() {
    use super::transfer::{Queue, Turn};
    let queue = Queue::new(1);
    let Turn::Now(first) = queue.join() else {
        panic!("a free slot is taken at once")
    };
    let (Turn::Wait(left), Turn::Wait(delivered), Turn::Wait(mut last)) =
        (queue.join(), queue.join(), queue.join())
    else {
        panic!("later requests wait")
    };
    drop(left);
    drop(first);
    // The slot skipped the request that left and reached the next one, which then
    // gives up without taking it; the slot must move on instead of leaking.
    drop(delivered);
    let slot = last.try_recv().expect("the slot reaches the last request");
    drop(slot);
    let Turn::Now(_again) = queue.join() else {
        panic!("a released slot is free again")
    };
}

#[tokio::test]
async fn folders_are_created_and_entries_renamed_without_replacing_others() {
    let remote = tempfile::tempdir().unwrap();
    let (browser, _socket, server) = subsystem_browser(FileFixture::new(remote.path())).await;
    fs::create_dir(remote.path().join("work")).unwrap();
    fs::write(remote.path().join("work/a.txt"), b"a").unwrap();
    fs::write(remote.path().join("work/b.txt"), b"b").unwrap();

    assert_eq!(
        browser.create_folder("/work", "new").await.unwrap(),
        "/work/new"
    );
    assert!(remote.path().join("work/new").is_dir());
    assert_eq!(browser.create_folder("/", "top").await.unwrap(), "/top");
    assert!(remote.path().join("top").is_dir());
    for (parent, name) in [("/work", "new"), ("/work", "a.txt")] {
        assert!(matches!(
            browser.create_folder(parent, name).await,
            Err(FilesError::Exists(_))
        ));
    }
    for (parent, name) in [
        ("/work", "a/b"),
        ("/work", ".."),
        ("/work", ""),
        ("work", "x"),
    ] {
        assert!(matches!(
            browser.create_folder(parent, name).await,
            Err(FilesError::Name(_))
        ));
    }

    assert_eq!(
        browser.rename("/work/a.txt", "c.txt").await.unwrap(),
        "/work/c.txt"
    );
    assert_eq!(fs::read(remote.path().join("work/c.txt")).unwrap(), b"a");
    assert!(matches!(
        browser.rename("/work/c.txt", "b.txt").await,
        Err(FilesError::Exists(_))
    ));
    assert_eq!(fs::read(remote.path().join("work/b.txt")).unwrap(), b"b");
    assert_eq!(
        browser.rename("/work/c.txt", "c.txt").await.unwrap(),
        "/work/c.txt"
    );
    assert_eq!(
        browser.rename("/work/new", "old").await.unwrap(),
        "/work/old"
    );
    assert!(remote.path().join("work/old").is_dir());
    for (path, name) in [("/", "x"), ("/work/c.txt", "../x"), ("/work/c.txt", "")] {
        assert!(matches!(
            browser.rename(path, name).await,
            Err(FilesError::Name(_))
        ));
    }
    assert!(browser.rename("/work/missing", "x").await.is_err());
    server.abort();
}

#[test]
fn entries_carry_the_modified_time_and_older_json_still_parses() {
    let mut attrs = FileAttributes::empty();
    attrs.permissions = Some(0o100644);
    attrs.size = Some(5);
    attrs.mtime = Some(1_700_000_000);
    let entry = Entry::remote("a.txt".into(), &attrs);
    assert_eq!((entry.size, entry.modified), (Some(5), Some(1_700_000_000)));
    attrs.mtime = None;
    assert_eq!(Entry::remote("a.txt".into(), &attrs).modified, None);

    let old: Entry =
        serde_json::from_str(r#"{"name":"b","directory":true,"regular":false,"size":null}"#)
            .unwrap();
    assert_eq!(old.modified, None);
}
