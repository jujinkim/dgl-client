# DaGaLi

**English** · [한국어](README.ko.md) · [日本語](README.ja.md)

**Reconnect less. Resume more.**

Let DGL handle SSH reconnection and tmux reattachment, so you can pick up where you left off.

DaGaLi (DGL) is a graphical SSH terminal for Android, macOS, Windows, and Linux.
Start a remote build from your laptop, then open the same tmux session on your phone to check its progress.

**Vibe** (experimental) brings SSH projects and desktop Local folders into one dashboard. Open a project to chat with agents, approve tools, edit code or start a project terminal. On large screens, drag tabs to view two chats or compare code and task progress side by side. Review Git diffs line by line and apply a whole isolated task. See the remaining limits and token use of every agent in one place, and choose which agent takes over when one reaches its limit. Reopen the same host account on another device to continue. [Setup and safeguards (Korean)](docs/VIBE.md)

Vibe asks before installing its bundled Rust runner for the first time. Open **Projects** to reinstall a newer version or enable automatic updates for selected hosts on this device. Automatic updates are off by default. Supported hosts are macOS and Linux on ARM64 or x86_64, and Windows x64. Python 3.9+ handles installation, startup checks and shared CLI hooks. Hosts do not need Rust or a compiler.

Use the project menu to switch projects or manage hosts. On wide screens, chat fills the workspace until you open a file. It moves beside the editor and expands again when you close the last file. Use the left toolbar for files, projects and Git changes, and the right toolbar for chat and tasks. Select a tool again to hide it. Drag a divider to resize a panel. In **Agents & settings**, expand an agent to manage hooks or choose **Models and roles** to edit defaults.

On phones, use **Chat**, **Files**, **Changes**, **Terminal** and **More**. Open **More** for projects, tasks, the run log, settings and the overview. Adding selected lines to a draft keeps the editor open.

[Website · ddal.ggak.life](https://ddal.ggak.life) · [Desktop downloads](#downloads-and-platforms) · [User guide (Korean)](docs/USAGE.md)

## Getting started

1. Enable SSH on the server, set a UTF-8 locale, and install tmux 3.3–3.7. On a Windows OpenSSH host, install psmux 3.4 or later and add the folder containing `psmux.exe` to the remote user's `PATH`.
2. In DGL, choose **Add SSH host**. Enter the host, port, and username, then save a password or private key.
3. On your first connection, compare the SHA-256 host key fingerprint with one you obtained independently, for example from the server console. Trust the key only if the fingerprints match.
4. Select an existing tmux session or choose **Create session**. Use the toolbar to split and resize panes.

To reuse the session name and starting directory after the session ends, open the session's **…** menu and choose **Register preset**.

On desktop, choose **Local** at the top of **Hosts** to work without SSH. DGL uses tmux on macOS and Linux, and psmux on Windows.

### If the connection drops

If the network drops while the app and connection tab are open, DGL tries to reconnect **up to three times**. The first attempt starts immediately, with a one-second wait before each remaining attempt.
If the session is still running, DGL reattaches to its current window and active pane, even if you switched panes from another client.

- DGL blocks input during recovery and never resends failed input.
- If all three attempts fail, choose **Try reconnecting again**. If you paused retries, choose **Retry refresh**.
- DGL stops automatic retries if authentication fails or the host key changes. Check the credentials or verify the new fingerprint before reconnecting.
- **Disconnect** leaves your tmux jobs running. Confirming **Delete** on a session, window, or pane ends it on the server.

If the host has no supported version of tmux or psmux, DGL opens a plain SSH shell. Processes in that shell may stop when you disconnect.

## Features

- **Hosts and sessions** — Manage multiple hosts, create or rename sessions and windows, and change pane layouts. Other tmux clients see the same layout.
- **Workspaces** — Arrange session tabs in groups on desktop and in Android windows at least 840 dp wide. In narrower Android windows, switch connections with the bottom tabs.
- **Mobile input** — Customize the shortcut bar and volume key macros, compose several lines before sending, or long-press to select and copy text.
- **[File previews](docs/USAGE.md#터미널-링크와-파일-미리보기)** — Select a link or path in shell or AI agent output to preview a screenshot, read Markdown, or jump to a line of source code.
- **[SFTP transfers and editing](docs/USAGE.md#sftp-파일-전송-experiment) (experimental)** — Browse remote folders, upload and download files, and edit UTF-8 text in DGL. On desktop, drag files to and from your file manager or automatically upload changes saved in an external editor.
- **[AI agent CLIs](docs/AGENT_STATUS.md)** — Launch a CLI in the active pane, monitor the foreground agent, and get notifications. Choose integrations per host and enable detailed status reporting for each CLI.
- **[Settings and sync](docs/CLOUD_SYNC.md)** — Export and import hosts and settings. File sync is experimental. SSH passwords, private keys, and passphrases stay on the device.

Change the interface language under **Settings → General → Language**. DGL supports English, Korean, and Japanese.

## Downloads and platforms

Download desktop packages and SHA-256 checksums from the [v0.5.4.464 pre-release](https://github.com/jujinkim/dgl-client/releases/tag/v0.5.4.464).
The source version is **0.5.4.464**. Check your installed version under **Settings → About app**.

| Platform | Package and installation | Testing status |
|---|---|---|
| Android 14–16 | A separate Android release process builds the APK (four ABIs) and AAB for Android 14 and later. GitHub Releases omit both. | Tested on emulators. Physical devices, keyboards, and network switching still need testing. |
| macOS Apple Silicon (ARM64) | Extract the ZIP and open `DaGaLi.app`. The app has an ad hoc signature and has not been notarized. | Checks cover the build, unit tests, and SSH/tmux. GUI and Keychain testing is pending. |
| Windows x64 | Extract the unsigned portable ZIP and run `dgl-desktop.exe`. An unsigned MSIX is available for Store submission. | The native MSVC build, DPAPI, and GUI still need user verification on Windows. Store submission is pending. |
| Linux x86_64 | On Ubuntu 24.04 or later, install the DEB or run the AppImage. Both use system graphics libraries. | X11 and Wayland desktop testing is pending. See the [Linux guide](docs/LINUX.md). |
| iOS / iPadOS | Unavailable | This repository has no iOS app source or Swift/Xcode target. |

All platforms share the Rust core and app ID `kim.jujin.dglc`. Android uses Compose and xterm.js. Desktop builds use GPUI and `alacritty_terminal`.
DGL supports tmux Control Mode 3.3–3.7. Server tests have covered 3.3a and 3.7c.

## Building from source

Set up the tools in the [development guide](docs/DEVELOPMENT.md), then run the commands for your platform from the repository root.
The packaging scripts build all five Vibe runners with Rustup, Python and pip. On the first build they cache Zig and cargo-zigbuild under `.tools/`. To reuse trusted binaries across client builds, set `DGL_VIBE_RUNNERS_DIR` to the absolute output path of `python3 scripts/build_vibe_runners.py`. A plain Cargo build embeds only the build host's runner.

### Android

Build and verify the Debug APK with JDK 17, the Android SDK and NDK, and Rust.

```sh
./gradlew :androidApp:assembleDebug
python3 scripts/collect_rust_android.py
```

Verification and distribution scripts use the original Debug APK without making copies.
For Google Play internal testing, run **Publish DGL internal test** manually from `main`.
See [Google Play setup](docs/DEVELOPMENT.md#google-play-내부-테스트-수동-배포) for signing keys, service account secrets, and initial registration.

### macOS

Install Xcode and the Metal Toolchain, then package the app.

```sh
python3 scripts/package_rust_mac.py
```

### Linux

Build the DEB and AppImage on Ubuntu 24.04 x86_64. See the [Linux build instructions](docs/LINUX.md) for dependencies.

```sh
python3 scripts/package_rust_linux.py
```

### Windows

Open the build menu with `scripts/run_windows.cmd` or run the following in PowerShell to build the portable ZIP.

```powershell
.\scripts\build_windows.ps1
```

Add `-Test` to run tests or `-Msix` to also build the Store package.
Unchanged builds reuse verified executables and packages. Old DGL intermediates are pruned automatically after packaging and tests.
Menu options 1 and 3 stop the running local Release executable, replace it, and launch the new version after the build and any selected tests succeed.
The [Windows guide](docs/WINDOWS.md) covers prerequisites and the manual CI workflow.

### Output paths

| Build output | Path |
|---|---|
| Android Debug APK | `androidApp/build/outputs/apk/debug/androidApp-debug.apk` |
| Android Release AAB | `androidApp/build/outputs/bundle/release/androidApp-release.aab` |
| macOS | `artifacts/rust-candidate/mac/DaGaLi.app` |
| Linux DEB | `artifacts/rust-candidate/linux/dagali_<version>_amd64.deb` |
| Linux AppImage | `artifacts/rust-candidate/linux/DaGaLi-<version>-x86_64.AppImage` |
| Windows ZIP | `artifacts/rust-candidate/windows/dgl-rust-windows-x64.zip` |

Builds include adaptive and monochrome icons on Android, ICNS on macOS, an executable icon on Windows, and PNGs in both Linux packages.
The [app icon guide](assets/app-icon/README.md) covers the source files and regeneration steps. Regular builds use the existing icons without conversion tools.

## Documentation

The guides below are in Korean.

- [Documentation index](docs/README.md) · [User guide](docs/USAGE.md) · [Development guide](docs/DEVELOPMENT.md)
- [Architecture](docs/ARCHITECTURE.md) · [Scripts](scripts/README.md)
- [Test coverage](docs/VALIDATION.md) · [Open tasks](TASKS.md) · [Security](docs/SECURITY.md)
- [Project history](docs/HISTORY.md)

## License

DGL is licensed under the [Apache License 2.0](LICENSE). See [Third-party notices](THIRD_PARTY_NOTICES.md) for dependency licenses.
