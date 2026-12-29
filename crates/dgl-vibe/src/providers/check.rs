//! What the last complete check of a CLI proved, for as long as nothing it depends on
//! changed. This only decides whether a role is offered to the planner. A job still
//! signs in, compares its model and proves its hook, so old evidence never grants anything.
use super::*;
use crate::{observer, process};
use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::sync::OnceLock;

const FRESH: f64 = 600.;
const TURN: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A CLI was started for this answer.
    New,
    Cached,
    /// Another worker was already asking the same question.
    Shared,
}

/// Any replacement or edit of a file, without reading it.
pub fn seal(path: &Path) -> String {
    let Ok(m) = path.metadata() else {
        return "-".into();
    };
    #[cfg(unix)]
    let id = {
        use std::os::unix::fs::MetadataExt;
        (m.ino(), m.ctime(), m.ctime_nsec())
    };
    #[cfg(windows)]
    let id = {
        use std::os::windows::fs::MetadataExt;
        (m.file_attributes(), m.creation_time(), 0)
    };
    format!("{} {:?} {id:?}", m.len(), m.modified().ok())
}

fn home(name: &str, folder: &str) -> PathBuf {
    std::env::var_os(name).map_or_else(|| HOME.join(folder), PathBuf::from)
}

/// A version manager's shim stays the same file while the CLI behind it changes.
fn shim(exe: &Path) -> bool {
    exe.components().any(|c| c.as_os_str() == "shims")
        || exe.file_stem().is_some_and(|name| {
            ["mise", "asdf", "volta", "volta-shim"].contains(&name.to_string_lossy().as_ref())
        })
}

/// The program, its environment and every local setting that can change what it may do.
/// None if a change could go unnoticed.
pub fn installation(agent: &str, cwd: &Path) -> Option<String> {
    let (own, global, local): (PathBuf, &[&str], &[&str]) = match agent {
        "Claude" => (
            home("CLAUDE_CONFIG_DIR", ".claude"),
            &[
                "/Library/Application Support/ClaudeCode/managed-settings.json",
                "/etc/claude-code/managed-settings.json",
                "C:/Program Files/ClaudeCode/managed-settings.json",
            ],
            &[".claude/settings.json", ".claude/settings.local.json"],
        ),
        "Codex" => (
            home("CODEX_HOME", ".codex"),
            &[
                "/etc/codex/config.toml",
                "/etc/codex/managed_config.toml",
                "/etc/codex/requirements.toml",
            ],
            &[".codex/config.toml", ".codex/hooks.json"],
        ),
        _ => return None,
    };
    // One Python start gives the search path to all threads that ask at once.
    static PATH: OnceLock<()> = OnceLock::new();
    PATH.get_or_init(|| {
        observer::cli_path();
    });
    let exe = process::executable(&agent.to_ascii_lowercase())?;
    let exe = dunce::canonicalize(exe).ok()?;
    if shim(&exe) {
        return None;
    }
    let mut files = vec![exe, HOME.join(".local/share/dgl-agent/v1/observer.py")];
    files.extend(
        [
            "settings.json",
            "remote-settings.json",
            "hooks.json",
            "config.toml",
        ]
        .map(|f| own.join(f)),
    );
    files.extend(global.iter().map(PathBuf::from));
    for dir in cwd.ancestors() {
        files.extend(local.iter().map(|name| dir.join(name)));
    }
    let mut env: Vec<_> = std::env::vars_os()
        .filter(|(name, _)| {
            let name = name.to_string_lossy();
            [
                "ANTHROPIC_",
                "CLAUDE_",
                "OPENAI_",
                "CODEX_",
                "AWS_",
                "GOOGLE_",
                "VERTEX_",
            ]
            .iter()
            .any(|p| name.starts_with(p))
        })
        .collect();
    env.sort();
    let files: Vec<_> = files.iter().map(|f| (f, seal(f))).collect();
    Some(digest(format!("{agent}\n{files:?}\n{env:?}")))
}

// A system or project override can move credentials to a keyring even when
// an old auth.json is still present. Unreadable config cannot prove otherwise.
fn codex_login(cwd: &Path) -> Option<String> {
    let own = home("CODEX_HOME", ".codex");
    let file = own.join("auth.json");
    if !file.is_file() {
        return None;
    }
    let configs = [
        own.join("config.toml"),
        PathBuf::from("/etc/codex/config.toml"),
        PathBuf::from("/etc/codex/managed_config.toml"),
        PathBuf::from("/etc/codex/requirements.toml"),
    ];
    for path in configs
        .into_iter()
        .chain(cwd.ancestors().map(|p| p.join(".codex/config.toml")))
    {
        match fs::read_to_string(path) {
            Ok(config) if !config.contains("credentials_store") => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => return None,
        }
    }
    Some(seal(&file))
}

pub fn stamp(agent: &str, cwd: &Path, known: &str) -> Option<String> {
    let mut login = String::new();
    if agent == "Codex" {
        // `account/read` needs a running app server. The login file stands in for it,
        // unless the credentials may be in a keyring instead.
        login = codex_login(cwd)?;
    }
    let base = installation(agent, cwd)?;
    Some(digest(format!("{base}\n{login}\n{known}")))
}

fn place(agent: &str, cwd: &Path) -> PathBuf {
    let key = digest(format!("{agent}\n{}", cwd.display()));
    ROOT.join("checks").join(&key[..32])
}
/// After a failure the next plan looks again, whatever the reason was.
pub fn forget(agent: &str, cwd: &Path) {
    let _ = fs::remove_file(place(agent, cwd));
}

/// Closing alone could leave the lock to a process that another thread is just
/// starting, until that one has replaced its copy of our files.
struct Held(File);
impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Starts a CLI and returns its models and login.
pub type Start<'a> = dyn FnMut(&mut dyn Sink) -> Result<(Value, String)> + 'a;

pub struct Evidence<'a> {
    file: PathBuf,
    stamp: Box<dyn Fn() -> Option<String> + 'a>,
}
impl<'a> Evidence<'a> {
    /// `known` is what the project's own check of this CLI recorded.
    pub fn new(agent: &'a str, cwd: &'a Path, known: &'a str) -> Self {
        Self {
            file: place(agent, cwd),
            stamp: Box::new(move || stamp(agent, cwd, known)),
        }
    }

    // The system releases the lock of a process that died, so no owner can go stale.
    fn lock(&self, sink: &mut dyn Sink) -> Result<Option<(Held, bool)>> {
        private_dir(self.file.parent().ok_or(Problem("storage"))?)?;
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.file)?;
        let end = Instant::now() + TURN;
        let mut waited = false;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some((Held(file), waited))),
                Err(fs::TryLockError::WouldBlock) if Instant::now() < end => (),
                Err(_) => return Ok(None),
            }
            waited = true;
            sink.tick(false)?;
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// The models of a CLI that works. `account` proves that the login is still the same
    /// one, `cold` runs before a CLI has to be started and `probe` starts it.
    pub fn obtain(
        &self,
        sink: &mut dyn Sink,
        account: &dyn Fn() -> Result<String>,
        cold: &mut dyn FnMut(),
        probe: &mut Start<'_>,
    ) -> Result<(Value, Source)> {
        let Some(initial) = (self.stamp)() else {
            cold();
            return Ok((probe(sink)?.0, Source::New));
        };
        // Evidence is an optimization. Trouble with its storage never fails a check.
        let held = match self.lock(sink) {
            Err(Problem("stale")) => return Err(Problem("stale")),
            other => other.unwrap_or(None),
        };
        let Some((mut held, waited)) = held else {
            cold();
            return Ok((probe(sink)?.0, Source::New));
        };
        // A waiting worker can outlive the configuration it started with.
        let Some(stamp) = (if waited {
            (self.stamp)()
        } else {
            Some(initial)
        }) else {
            cold();
            return Ok((probe(sink)?.0, Source::New));
        };
        let file = &mut held.0;
        let mut text = String::new();
        let _ = (&mut *file).take(1024 * 1024).read_to_string(&mut text);
        let old: Value = serde_json::from_str(&text).unwrap_or_default();
        if old["stamp"] == stamp
            && (0.0..FRESH).contains(&(now() - old.f("at")))
            && old["models"].as_object().is_some_and(|m| !m.is_empty())
        {
            let same = account()?;
            if old["account"] == digest(format!("{}{same}", old.s("salt"))) {
                let source = if waited {
                    Source::Shared
                } else {
                    Source::Cached
                };
                return Ok((old["models"].clone(), source));
            }
        }
        cold();
        let _ = file.set_len(0);
        let (models, account) = probe(sink)?;
        // A login or setting that changed meanwhile may not be what was checked.
        if (self.stamp)().as_ref() == Some(&stamp) {
            let salt = uid();
            let account = digest(format!("{salt}{account}"));
            let entry =
                json!({"stamp":stamp,"salt":salt,"account":account,"at":now(),"models":models});
            let _ = file
                .rewind()
                .and_then(|_| file.write_all(entry.to_string().as_bytes()));
        }
        Ok((models, Source::New))
    }
}

/// Who is signed in now, as far as a check without a session can tell.
/// For Codex the stamp already contains the login file.
pub fn account(agent: &str, cwd: &Path) -> Result<String> {
    if agent == "Claude" {
        claude::account(cwd)
    } else {
        Ok(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    struct Host {
        dir: tempfile::TempDir,
        stamp: RefCell<Option<String>>,
        account: RefCell<Result<String>>,
        starts: Cell<usize>,
    }
    impl Host {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
                stamp: RefCell::new(Some("one".into())),
                account: RefCell::new(Ok("me".into())),
                starts: Cell::new(0),
            }
        }
        fn check(&self, result: Result<Value>) -> Result<(Value, Source)> {
            let evidence = Evidence {
                file: self.dir.path().join("checks/file"),
                stamp: Box::new(|| self.stamp.borrow().clone()),
            };
            evidence.obtain(
                &mut (),
                &|| self.account.borrow().clone(),
                &mut || self.starts.set(self.starts.get() + 1),
                &mut |_| Ok((result.clone()?, self.account.borrow().clone()?)),
            )
        }
        fn file(&self) -> PathBuf {
            self.dir.path().join("checks/file")
        }
    }

    #[test]
    fn evidence_ends_with_any_change_of_login_installation_or_time() -> Result<()> {
        let host = Host::new();
        let models = json!({"fixture":["high"]});
        let ok = || Ok(models.clone());
        assert_eq!(host.check(ok())?.1, Source::New);
        assert_eq!(
            host.check(Err(Problem("missing")))?,
            (models.clone(), Source::Cached)
        );
        assert_eq!(host.starts.get(), 1);
        // Neither who is signed in nor any credential is readable in the file.
        assert!(!fs::read_to_string(host.file())?.contains(r#""me""#));
        *host.account.borrow_mut() = Ok("someone else".into());
        assert_eq!(host.check(ok())?.1, Source::New);
        *host.stamp.borrow_mut() = Some("updated".into());
        assert_eq!(host.check(ok())?.1, Source::New);
        assert_eq!(host.check(ok())?.1, Source::Cached);
        for age in [FRESH + 1., -5.] {
            let mut old: Value = serde_json::from_str(&fs::read_to_string(host.file())?)?;
            old["at"] = json!(now() - age);
            fs::write(host.file(), old.to_string())?;
            assert_eq!(host.check(ok())?.1, Source::New);
        }
        // Signed out. No CLI has to start to find that out.
        let before = host.starts.get();
        *host.account.borrow_mut() = Err(Problem("login"));
        assert_eq!(host.check(ok()).err(), Some(Problem("login")));
        assert_eq!(host.starts.get(), before);
        // Without a complete stamp nothing is reused and nothing is saved.
        *host.account.borrow_mut() = Ok("someone else".into());
        *host.stamp.borrow_mut() = None;
        assert_eq!(host.check(ok())?.1, Source::New);
        assert_eq!(host.check(ok())?.1, Source::New);
        Ok(())
    }

    #[test]
    fn a_failed_or_damaged_check_leaves_no_evidence() -> Result<()> {
        let host = Host::new();
        let ok = || Ok(json!({"fixture":[]}));
        host.check(ok())?;
        *host.stamp.borrow_mut() = Some("two".into());
        assert_eq!(
            host.check(Err(Problem("provider"))).err(),
            Some(Problem("provider"))
        );
        *host.stamp.borrow_mut() = Some("one".into());
        assert_eq!(host.check(ok())?.1, Source::New);
        for text in ["", "{", "[]", r#"{"stamp":"one"}"#] {
            fs::write(host.file(), text)?;
            assert_eq!(host.check(ok())?.1, Source::New);
        }
        assert_eq!(host.check(ok())?.1, Source::Cached);
        Ok(())
    }

    #[test]
    fn simultaneous_checks_start_one_cli_and_a_stopped_waiter_leaves() {
        let dir = tempfile::tempdir().unwrap();
        let starts = std::sync::atomic::AtomicUsize::new(0);
        let barrier = std::sync::Barrier::new(4);
        let obtain = |sink: &mut dyn Sink, pause: u64| {
            Evidence {
                file: dir.path().join("checks/file"),
                stamp: Box::new(|| Some("one".into())),
            }
            .obtain(
                sink,
                &|| Ok("me".into()),
                &mut || {
                    starts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                },
                &mut |_| {
                    std::thread::sleep(Duration::from_millis(pause));
                    Ok((json!({"fixture":[]}), "me".into()))
                },
            )
        };
        let sources: Vec<_> = std::thread::scope(|scope| {
            let all: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        obtain(&mut (), 150).unwrap().1
                    })
                })
                .collect();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(starts.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(sources.iter().filter(|s| **s == Source::New).count(), 1);
        struct Stopped;
        impl Sink for Stopped {
            fn tick(&mut self, _: bool) -> Result<()> {
                Err(Problem("stale"))
            }
        }
        let owner = File::open(dir.path().join("checks/file")).unwrap();
        owner.lock().unwrap();
        assert_eq!(obtain(&mut Stopped, 0).err(), Some(Problem("stale")));
    }

    #[test]
    fn a_seal_notices_edits_and_replacements_and_shims_are_never_trusted() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("cli");
        assert_eq!(seal(&file), "-");
        fs::write(&file, "one")?;
        let first = seal(&file);
        assert_eq!(seal(&file), first);
        // As npm does it: a new file of the same size with the same fixed date.
        let time = file.metadata()?.modified()?;
        let next = dir.path().join("next");
        fs::write(&next, "two")?;
        File::options()
            .write(true)
            .open(&next)?
            .set_modified(time)?;
        fs::rename(&next, &file)?;
        assert_ne!(seal(&file), first);
        for path in [
            "/home/me/.asdf/shims/codex",
            "/opt/mise/bin/mise",
            "/v/volta-shim",
        ] {
            assert!(shim(Path::new(path)));
        }
        assert!(!shim(Path::new(
            "/home/me/.local/share/claude/versions/2.1.3"
        )));
        assert!(installation("Grok", dir.path()).is_none());
        Ok(())
    }
}
