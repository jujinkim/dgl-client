//! Package a closed table of host binaries. The code sent to a host is
//! selected from this table only, never fetched or built on the host.
use flate2::{Compression, write::ZlibEncoder};
use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const TARGETS: [&str; 5] = [
    "darwin-aarch64",
    "darwin-x86_64",
    "linux-aarch64",
    "linux-x86_64",
    "windows-x86_64",
];

fn native() -> (String, PathBuf) {
    // A plain cargo test/run only needs the build machine's runner. Give the
    // nested build its own target directory: the caller already holds Cargo's
    // lock, and may be building a client for an entirely different platform.
    for path in [
        "../dgl-vibe/src",
        "../dgl-vibe/Cargo.toml",
        "agent/observer.py",
        "../../Cargo.toml",
        "../../Cargo.lock",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let host = env::var("HOST").unwrap();
    let arch = host.split('-').next().unwrap();
    let system = if host.contains("-windows-") {
        "windows"
    } else if host.ends_with("-darwin") {
        "darwin"
    } else if host.contains("-linux-") {
        "linux"
    } else {
        panic!("Set DGL_VIBE_RUNNERS_DIR for builds on {host}");
    };
    let target =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../target/vibe-host");
    let cargo_home = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| env::home_dir().unwrap().join(".cargo"));
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let root = root.parent().unwrap().parent().unwrap();
    let flags = format!(
        "--remap-path-prefix={}=/cargo\x1f--remap-path-prefix={}=/dgl",
        cargo_home.display(),
        root.display()
    );
    let status = Command::new(env::var_os("CARGO").unwrap())
        .args([
            "build",
            "--locked",
            "--profile",
            "vibe",
            "-p",
            "dgl-vibe",
            "--target",
            &host,
            "--target-dir",
        ])
        .arg(&target)
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env("CARGO_ENCODED_RUSTFLAGS", flags)
        .env_remove("RUSTFLAGS")
        .status()
        .expect("start cargo for the Vibe host");
    assert!(status.success(), "could not build the native Vibe runner");
    let exe = if system == "windows" {
        "dgl-vibe.exe"
    } else {
        "dgl-vibe"
    };
    (
        format!("{system}-{arch}"),
        target.join(&host).join("vibe").join(exe),
    )
}

// Reject mislabeled or incomplete prebuilt inputs during packaging, before a
// client could offer to install an executable for the wrong operating system.
fn matches_target(name: &str, bytes: &[u8]) -> bool {
    let Some((os, arch)) = name.split_once('-') else {
        return false;
    };
    match (os, arch) {
        ("darwin", "aarch64" | "x86_64") => {
            bytes.starts_with(b"\xcf\xfa\xed\xfe")
                && bytes.get(4..8)
                    == Some(if arch == "aarch64" {
                        &[12, 0, 0, 1]
                    } else {
                        &[7, 0, 0, 1]
                    })
        }
        ("linux", "aarch64" | "x86_64") => {
            bytes.starts_with(b"\x7fELF\x02\x01")
                && bytes.get(18..20)
                    == Some(if arch == "aarch64" {
                        &[183, 0]
                    } else {
                        &[62, 0]
                    })
        }
        ("windows", "x86_64") if bytes.starts_with(b"MZ") && bytes.len() >= 64 => {
            let at = u32::from_le_bytes(bytes[60..64].try_into().unwrap()) as usize;
            bytes
                .get(at..)
                .is_some_and(|header| header.starts_with(b"PE\0\0\x64\x86"))
        }
        _ => false,
    }
}

// The runner is versioned yymmdd.build, apart from the app. Cargo's third part is always 0.
fn runner_version() -> String {
    let path = "../dgl-vibe/Cargo.toml";
    println!("cargo:rerun-if-changed={path}");
    let manifest = fs::read_to_string(path).unwrap();
    manifest
        .lines()
        .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix(".0\""))
        .filter(|v| {
            v.split_once('.').is_some_and(|(day, build)| {
                day.len() == 6 && day.parse::<u32>().is_ok() && build.parse::<u32>().is_ok()
            })
        })
        .expect("dgl-vibe needs a yymmdd.build version")
        .to_owned()
}

fn embed(out: &Path, table: &mut String, version: &str, name: &str, path: &Path) {
    let bytes = fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    assert!(
        bytes.len() <= 64 * 1024 * 1024 && matches_target(name, &bytes),
        "invalid Vibe runner for {name}"
    );
    let marker = format!("DGL-VIBE-RUNNER:{version}!").into_bytes();
    assert!(
        bytes.windows(marker.len()).any(|window| window == marker),
        "Vibe runner for {name} is not version {version}"
    );
    let hash = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let mut stream = ZlibEncoder::new(Vec::new(), Compression::default());
    stream.write_all(&bytes).unwrap();
    let data = stream.finish().unwrap();
    assert!(data.len() <= 64 * 1024 * 1024);
    fs::write(out.join(format!("{name}.zlib")), data).unwrap();
    table.push_str(&format!(
        "Runner {{ target: {name:?}, sha256: {hash:?}, size: {}, data: include_bytes!(\"{name}.zlib\") }},\n",bytes.len()
    ));
}

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut table = String::from("&[\n");
    let version = runner_version();
    println!("cargo:rustc-env=DGL_VIBE_RUNNER_VERSION={version}");
    println!("cargo:rerun-if-env-changed=DGL_VIBE_RUNNERS_DIR");
    if let Some(dir) = env::var_os("DGL_VIBE_RUNNERS_DIR") {
        for name in TARGETS {
            let path = Path::new(&dir).join(name);
            println!("cargo:rerun-if-changed={}", path.display());
            embed(&out, &mut table, &version, name, &path);
        }
    } else {
        let (name, exe) = native();
        embed(&out, &mut table, &version, &name, &exe);
    }
    table.push_str("]\n");
    fs::write(out.join("vibe_runners.rs"), table).unwrap();
}
