//! Bounded subprocess I/O. No process inherits a client pipe or diagnostic stream.
use crate::common::*;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;

pub fn executable(name: &str) -> Option<PathBuf> {
    std::env::split_paths(crate::observer::cli_path())
        .filter(|p| p.is_absolute())
        .find_map(|p| {
            #[cfg(windows)]
            let candidates = [
                p.join(format!("{name}.exe")),
                p.join(format!("{name}.cmd")),
                p.join(format!("{name}.bat")),
            ];
            #[cfg(unix)]
            let candidates = [p.join(name)];
            candidates.into_iter().find(|path| {
                #[cfg(unix)]
                if rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_err() {
                    return false;
                }
                path.is_file()
            })
        })
}

pub fn quiet(cmd: &mut Command) -> &mut Command {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd
}

#[cfg(unix)]
pub fn isolate(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe, does not allocate or take any locks.
    unsafe {
        cmd.pre_exec(|| rustix::process::setsid().map(|_| ()).map_err(Into::into));
    }
}
#[cfg(windows)]
pub fn isolate(_: &mut Command) {}

pub fn terminate(child: &mut Child) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    #[cfg(windows)]
    {
        let _ = run(
            Command::new("taskkill").args(["/PID", &child.id().to_string(), "/T", "/F"]),
            None,
            5,
            65536,
        );
    }
    #[cfg(unix)]
    {
        use rustix::process::{Pid, Signal, kill_process_group};
        if let Some(pid) = Pid::from_raw(child.id() as i32) {
            let _ = kill_process_group(pid, Signal::TERM);
            for _ in 0..100 {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                thread::sleep(Duration::from_millis(20));
            }
            let _ = kill_process_group(pid, Signal::KILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

fn drain(stream: impl Read + Send + 'static, limit: usize) -> mpsc::Receiver<Result<Vec<u8>>> {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut data = Vec::new();
        let result = stream
            .take(limit as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|_| Problem("interrupted"))
            .and_then(|_| require(data.len() <= limit, "large"))
            .map(|_| data);
        let _ = tx.send(result);
    });
    rx
}

// Drain stdout/stderr concurrently with stdin, including on platforms without
// pollable pipes. Descendants holding a pipe open cannot extend the deadline.
pub fn run(cmd: &mut Command, input: Option<&[u8]>, seconds: u64, limit: usize) -> Result<Output> {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    quiet(cmd).stdout(Stdio::piped()).stderr(Stdio::piped());
    if input.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn()?;
    let stdout = drain(child.stdout.take().unwrap(), limit);
    let stderr = drain(child.stderr.take().unwrap(), 1024 * 1024);
    let mut sent = None;
    if let (Some(data), Some(mut stdin)) = (input, child.stdin.take()) {
        let data = data.to_vec();
        let (tx, rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let _ = tx.send(stdin.write_all(&data));
        });
        sent = Some(rx);
    }
    let remaining = || deadline.saturating_duration_since(Instant::now());
    let result = (|| {
        let stdout = stdout
            .recv_timeout(remaining())
            .map_err(|_| Problem("timeout"))??;
        let stderr = stderr
            .recv_timeout(remaining())
            .map_err(|_| Problem("timeout"))??;
        if let Some(sent) = sent {
            sent.recv_timeout(remaining())
                .map_err(|_| Problem("timeout"))??;
        }
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(Output {
                    code: status.code(),
                    stdout,
                    stderr,
                });
            }
            require(!remaining().is_zero(), "timeout")?;
            thread::sleep(Duration::from_millis(2));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
