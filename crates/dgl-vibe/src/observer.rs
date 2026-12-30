//! Shared observer boundary. Run only the embedded copy under isolated Python,
//! never import anything from the project or the installed hook. The observer
//! knows the host's hook formats. Only this runner can read the chat database.
use crate::{
    common::*,
    process,
    providers::{AGENTS, Options, Session},
};
use rusqlite::OpenFlags;
use std::process::Command;
use std::sync::{LazyLock, OnceLock};
static CLI_PATH: OnceLock<std::ffi::OsString> = OnceLock::new();

const SOURCE: &str = include_str!("../../dgl-core/agent/observer.py");
const BRIDGE: &str = r#"import json,sys
s,q=json.load(sys.stdin)
g={'__name__':'dgl_observer'}
exec(compile(s,'dgl-observer','exec'),g)
print(json.dumps([g['vibe_observer'](q,s),g['os'].environ['PATH']],ensure_ascii=False))"#;

pub fn code(value: &str, default: &'static str) -> Problem {
    const CODES: &[&str] = &[
        "missing",
        "old",
        "version_failed",
        "version_timeout",
        "version_timeout_macos",
        "first_launch",
        "inspection",
        "config",
        "json",
        "symlink",
        "setup_config",
        "setup_json",
        "setup_symlink",
        "setup_changed",
        "setup_unsupported",
        "setup_locked",
        "setup_python",
        "setup_failed",
        "installer",
        "update_failed",
        "codex_hooks",
        "codex_session",
        "agy_session",
        "permission_mode",
        "inactive",
        "unchecked",
        "hook",
        "repair",
        "helper",
        "hooks_disabled",
        "startup_hook",
        "login",
        "model",
        "no_models",
        "provider",
        "usage_limit",
        "resume",
        "protocol",
        "timeout",
        "interrupted",
        "busy",
        "invalid",
        "stale",
    ];
    Problem(
        CODES
            .iter()
            .copied()
            .find(|v| *v == value)
            .unwrap_or(default),
    )
}

pub fn python() -> std::ffi::OsString {
    std::env::var_os("DGL_VIBE_PYTHON").unwrap_or_else(|| {
        if cfg!(windows) {
            "python.exe".into()
        } else {
            "python3".into()
        }
    })
}
fn call(q: &Value) -> Result<Value> {
    let input = serde_json::to_vec(&(SOURCE, q))?;
    let result = process::run(
        Command::new(python()).args(["-I", "-X", "utf8", "-u", "-c", BRIDGE]),
        Some(&input),
        30,
        1024 * 1024,
    )
    .map_err(|_| Problem("inspection"))?;
    require(result.code == Some(0), "inspection")?;
    let (data, path): (Value, String) =
        serde_json::from_slice(&result.stdout).map_err(|_| Problem("inspection"))?;
    let _ = CLI_PATH.set(path.into());
    require(data.is_object(), "inspection")?;
    Ok(data)
}

pub fn cli_path() -> &'static std::ffi::OsStr {
    if CLI_PATH.get().is_none() {
        let _ = call(&json!({"op":"path"}));
    }
    CLI_PATH.get_or_init(|| std::env::var_os("PATH").unwrap_or_default())
}

pub fn manager_command(key: &str, generation: &str) -> Result<String> {
    let path = dunce::canonicalize(std::env::current_exe()?)?;
    let python = PathBuf::from(python());
    let args = json!([path, "manage", key, generation, python]);
    #[cfg(windows)]
    {
        Ok(call(&json!({"op":"command","argv":args}))?
            .required("command")?
            .to_owned())
    }
    #[cfg(unix)]
    {
        let mut cmd = String::from("exec");
        for arg in args.list() {
            let arg = arg.as_str().ok_or(Problem("path"))?;
            require(!arg.contains(['\n', '\r', '\0']), "path")?;
            cmd.push_str(" '");
            cmd.push_str(&arg.replace('\'', "'\\''"));
            cmd.push('\'');
        }
        Ok(cmd)
    }
}

fn compatible(hash: &str, agent: &str) -> bool {
    static CURRENT: LazyLock<String> = LazyLock::new(|| digest(SOURCE));
    // The earliest recorder cannot prove Agy session/load. The other known
    // versions implement the same challenge protocol as the bundled observer.
    match hash {
        "1a0fe39225cfcd989555c858aae5515c7b023a2d5798bb0b84ebf240c1a57660" => agent != "Agy",
        "5bb85c0d337e5f164899d08f38b878774f81962d15e663158b8d6570696dcad4"
        | "eda2d0de544eb50ce875e9de24e9ed4c80838d686ade3c5bdaf6d8f30efa31cd"
        | "895a1150fdec1fd362d7fd159efd834e8b0e9cf85a1817f4a70c2819814ff57f" => true,
        other => other == *CURRENT,
    }
}
pub fn recorder(agent: &str) -> bool {
    let path = HOME.join(".local/share/dgl-agent/v1/observer.py");
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && !linked(&m) && m.len() < 1024 * 1024)
    {
        return false;
    }
    std::fs::read_to_string(path)
        .is_ok_and(|source| compatible(&digest(source.replace("\r\n", "\n")), agent))
}

fn revisions() -> Result<Value> {
    let file = HOME.join(".local/share/dgl-agent/v1/events.sqlite");
    let mut result = json!({});
    if file.is_file() {
        let db = Db::open_with_flags(
            file,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(Duration::from_millis(100))?;
        for row in db.many("SELECT key,value FROM meta WHERE key LIKE 'setup:%'", [])? {
            if let Some(agent) = row.s("key").strip_prefix("setup:") {
                result[agent] = row["value"].clone();
            }
        }
    }
    Ok(result)
}
pub fn retain_current(profiles: &mut Value) {
    if let Some(map) = profiles.as_object_mut()
        && map.values().any(|p| p.get("token").is_some())
    {
        let current = revisions();
        map.retain(|agent, p| {
            p.get("token").is_none()
                || current
                    .as_ref()
                    .is_ok_and(|v| p["config"]["revision"] == v.s(agent))
        });
    }
}

fn routes_from(agent: &str, details: &Value) -> Result<Value> {
    if !details.s("error").is_empty() {
        return Err(code(details.s("error"), "inspection"));
    }
    require(recorder(agent), "helper")?;
    Ok(details["routes"].clone())
}
pub fn routes(agent: &str, mux: &str) -> Result<Value> {
    require(AGENTS.contains(&agent), "invalid")?;
    routes_from(
        agent,
        &call(&json!({"agent":agent,"op":"check","tmux":mux}))?,
    )
}

fn installer_for(agent: &str, exe: &Path, home: &Path) -> &'static str {
    let Ok(target) = dunce::canonicalize(exe) else {
        return "";
    };
    match agent {
        "Claude" => {
            let versions = home.join(".local/share/claude/versions");
            if target.parent() == Some(versions.as_path()) {
                return "native";
            }
            let Ok(relative) = target.strip_prefix(&versions) else {
                return "";
            };
            let bundle = relative.to_string_lossy().replace('\\', "/");
            static RELEASE: LazyLock<regex::Regex> = LazyLock::new(|| {
                regex::Regex::new(
                    r"^bundles/([0-9]+\.[0-9]+\.[0-9]+)@[\w.-]+/claude\.app/Contents/MacOS/claude$",
                )
                .unwrap()
            });
            if let Some(m) = RELEASE.captures(&bundle) {
                let link = versions.join(&m[1]);
                if link.is_symlink() && dunce::canonicalize(link).is_ok_and(|p| p == target) {
                    return "native";
                }
            }
        }
        "Agy" if target == home.join(".local/bin/agy") && !exe.is_symlink() => {
            if process::run(
                Command::new(exe)
                    .env("PATH", cli_path())
                    .args(["update", "--help"]),
                None,
                5,
                1024 * 1024,
            )
            .is_ok_and(|o| {
                o.code == Some(0)
                    && [&o.stdout, &o.stderr]
                        .iter()
                        .any(|v| String::from_utf8_lossy(v).contains("Usage of update:"))
            }) {
                return "native";
            }
        }
        "Codex" => {
            let dir = std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".codex"));
            if target.starts_with(dir.join("packages/standalone")) {
                return "native";
            }
            if target.ends_with("node_modules/@openai/codex/bin/codex.js")
                && process::executable("npm").is_some()
            {
                return "npm";
            }
        }
        "Grok"
            if target.to_string_lossy().contains("Caskroom/grok-build/")
                && process::executable("brew").is_some() =>
        {
            return "brew";
        }
        _ => (),
    }
    ""
}

fn installer(agent: &str) -> &'static str {
    process::executable(&agent.to_ascii_lowercase())
        .map_or("", |exe| installer_for(agent, &exe, &HOME))
}
pub fn update(agent: &str) -> Result<()> {
    let args: &[&str] = match (agent, installer(agent)) {
        ("Claude", "native") => &["claude", "update"],
        ("Codex", "native") => &["codex", "update"],
        ("Agy", "native") => &["agy", "update"],
        ("Grok", "brew") => &["brew", "upgrade", "--cask", "grok-build"],
        ("Codex", "npm") => &["npm", "install", "-g", "@openai/codex@latest"],
        _ => return Err(Problem("installer")),
    };
    require(
        call(&json!({"op":"inUse","agent":agent}))?["busy"] == false,
        "busy",
    )?;
    let exe = process::executable(args[0]).ok_or(Problem("installer"))?;
    require(
        process::run(
            Command::new(exe)
                .env("PATH", cli_path())
                .args(&args[1..])
                .current_dir(&*HOME),
            None,
            100,
            1024 * 1024,
        )
        .is_ok_and(|out| out.code == Some(0)),
        "update_failed",
    )
}

fn automatic(agent: &str) -> Result<()> {
    let _exe = process::executable(&agent.to_ascii_lowercase()).ok_or(Problem("missing"))?;
    #[cfg(target_os = "macos")]
    if process::run(
        Command::new("/usr/bin/xattr")
            .args(["-p", "com.apple.quarantine"])
            .arg(_exe),
        None,
        1,
        65536,
    )
    .is_ok_and(|o| o.code == Some(0) && !o.stdout.is_empty())
    {
        return Err(Problem("first_launch"));
    }
    Ok(())
}
pub fn hook(q: &Value, mux: &str) -> Result<Value> {
    let mut input = json!({"op":"hook","agent":q["agent"],"tmux":mux,"install":q["install"],"token":q.required("token")?});
    if let Some(detail) = q.get("detailed") {
        input["detailed"] = detail.clone();
    }
    let data = call(&input).map_err(|_| Problem("setup_failed"))?;
    if data.s("error").starts_with("setup_") {
        return Err(code(data.s("error"), "setup_failed"));
    }
    Ok(data)
}
pub fn discover(
    agent: &str,
    path: &Path,
    mux: &str,
    auto: bool,
    inspection: Option<Value>,
) -> Value {
    let mut result = json!({"agent":agent,"version":"","models":{},"error":"","installer":"","installed":false,"active":false,"login":false});
    let action = (|| -> Result<()> {
        if auto {
            automatic(agent)?;
        }
        let data = match inspection {
            Some(v) => v,
            None => call(&json!({"op":"probe","agent":agent,"tmux":mux}))?,
        };
        result["installer"] = json!(installer(agent));
        let config = &data["config"];
        if config.is_object() {
            result.merge(json!({"version":prefix(config.s("version"),100),"installed":config.flag("installed"),"path":config["path"],"config":config}));
        }
        if let Some(token) = data.get("token") {
            result["token"] = token.clone();
        }
        let routes = routes_from(agent, &data)?;
        let mut session = Session::new(agent, path, Options::default())?;
        let models = session.start(&routes, &mut ())?;
        // An empty list is a completed check. Older profiles lack the key.
        result.merge(
            json!({"models":models,"fastModels":session.fast_models,"active":true,"login":true}),
        );
        Ok(())
    })();
    if let Err(e) = action {
        result["error"] = json!(e.0);
    }
    result
}
pub fn sample(agent: &str) -> Result<Value> {
    automatic(agent)?;
    let folder = ROOT.join("usage");
    private_dir(&folder)?;
    Session::new(
        agent,
        &folder,
        Options {
            idle: true,
            ..Default::default()
        },
    )?
    .read_quota()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_recorders_must_prove_the_requested_provider_session() {
        let first = "1a0fe39225cfcd989555c858aae5515c7b023a2d5798bb0b84ebf240c1a57660";
        let previous = "895a1150fdec1fd362d7fd159efd834e8b0e9cf85a1817f4a70c2819814ff57f";
        for agent in AGENTS {
            assert_eq!(compatible(first, agent), agent != "Agy");
            assert!(compatible(previous, agent));
            assert!(compatible(&digest(SOURCE), agent));
            assert!(!compatible(&digest(format!("{SOURCE}\n# edited")), agent));
        }
    }

    #[cfg(unix)]
    #[test]
    fn native_claude_bundle_requires_an_exact_version_link() -> Result<()> {
        let home = tempfile::tempdir()?;
        let home = dunce::canonicalize(home.path())?;
        let versions = home.join(".local/share/claude/versions");
        let exe = versions.join("bundles/2.3.4@test-darwin/claude.app/Contents/MacOS/claude");
        std::fs::create_dir_all(exe.parent().unwrap())?;
        std::fs::write(&exe, [])?;
        std::os::unix::fs::symlink(&exe, versions.join("2.3.5"))?;
        assert_eq!(installer_for("Claude", &exe, &home), "");
        std::os::unix::fs::symlink(&exe, versions.join("2.3.4"))?;
        assert_eq!(installer_for("Claude", &exe, &home), "native");
        let other = versions.join("2.3.3");
        std::fs::write(&other, [])?;
        assert_eq!(installer_for("Claude", &other, &home), "native");
        Ok(())
    }
}
