//! DGL's opt-in, account-local Vibe runner. Only serve owns the client pipe.
//! Managers and one-use workers are separate processes that survive a disconnect.
mod common;
mod editor;
mod fast;
mod git;
mod host;
mod jobs;
mod metrics;
mod observer;
mod process;
mod providers;
mod question;
mod role;
mod store;

use common::*;

fn run() -> Result<()> {
    #[cfg(unix)]
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    match arguments.as_slice() {
        // Also read as data by the bootstrap. Never run an unfamiliar binary to query its version.
        [cmd] if cmd == "--version" => {
            println!(
                "{}",
                concat!(
                    "DGL-VIBE-RUNNER:",
                    env!("CARGO_PKG_VERSION_MAJOR"),
                    ".",
                    env!("CARGO_PKG_VERSION_MINOR"),
                    "!"
                )
            );
            Ok(())
        }
        [cmd, mux, session_mux] if cmd == "serve" => host::serve(
            serde_json::from_str(mux)?,
            serde_json::from_str(session_mux)?,
        ),
        [cmd, key, token, python] if cmd == "manage" && valid_id(key) && valid_id(token) => {
            host::manage(key, token, python)
        }
        [cmd, key, token] if cmd == "worker" && valid_id(key) && valid_id(token) => {
            jobs::worker(&store::open()?, key, token)
        }
        _ => Err(Problem("invalid")),
    }
}

fn main() {
    // Never echo a chat, a path, CLI diagnostics or credentials to the tmux pane.
    std::panic::set_hook(Box::new(|_| {}));
    if run().is_err() {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod test_support;
