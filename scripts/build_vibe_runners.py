#!/usr/bin/env python3
"""Build the five SSH host runners once, before packaging any client or Android ABI."""
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from vibe_runner_version import check as check_version

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "scripts/vibe-build-tools.txt"
TARGETS = {
    "darwin-aarch64": "aarch64-apple-darwin",
    "darwin-x86_64": "x86_64-apple-darwin",
    "linux-aarch64": "aarch64-unknown-linux-musl",
    "linux-x86_64": "x86_64-unknown-linux-musl",
    "windows-x86_64": "x86_64-pc-windows-gnu",
}


def tool_path():
    """No system-wide pip install. A partial installation never becomes the build toolchain."""
    cache = ROOT / ".tools"
    destination = cache / ("vibe-" + hashlib.sha256(TOOLS.read_bytes()).hexdigest()[:16])
    if not destination.is_dir():
        cache.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=cache) as stage:
            tools = Path(stage) / "tools"
            subprocess.run([sys.executable, "-m", "pip", "install", "--disable-pip-version-check",
                            "--target", str(tools), "--require-hashes", "--no-deps", "--only-binary=:all:",
                            "-r", str(TOOLS)], cwd=ROOT, check=True)
            if os.name == "nt":
                subprocess.run(["cargo", "install", "--locked", "--root", str(tools), "cargo-zigbuild",
                                "--version", "=0.25.1"], cwd=ROOT, check=True)
            try:
                tools.rename(destination)
            except OSError:
                if not destination.is_dir():
                    raise
    return os.pathsep.join([str(destination / "ziglang"), str(destination / "bin"), os.environ["PATH"]])


def build():
    # An explicit build input allows offline packaging and byte-identical runners
    # across clients built on different machines. Never use this path on the SSH host.
    if os.environ.get("DGL_VIBE_RUNNERS_DIR"):
        directory = Path(os.environ["DGL_VIBE_RUNNERS_DIR"]).resolve(strict=True)
        for name in TARGETS:
            if not (directory / name).is_file():
                raise ValueError(f"Missing Vibe runner: {directory / name}")
        return str(directory)
    check_version()
    env = dict(os.environ, PATH=tool_path())
    for key in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_TARGET", "CARGO_TARGET_DIR",
                "CC", "CXX", "AR", "SDKROOT"):
        env.pop(key, None)
    # The runner leaves the build machine. Strip local source paths from panic locations too.
    cargo_home = Path(env.get("CARGO_HOME", Path.home() / ".cargo"))
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join([
        f"--remap-path-prefix={cargo_home}=/cargo", f"--remap-path-prefix={ROOT}=/dgl"])
    installed = subprocess.check_output(["rustup", "target", "list", "--installed"], cwd=ROOT, env=env, text=True)
    missing = sorted(set(TARGETS.values()) - set(installed.splitlines()))
    if missing:
        subprocess.run(["rustup", "target", "add", *missing], cwd=ROOT, env=env, check=True)
    target = ROOT / "target/vibe-cross"
    args = ["cargo", "zigbuild", "--locked", "-p", "dgl-vibe", "--profile", "vibe", "--target-dir", str(target)]
    for triple in TARGETS.values():
        args.extend(["--target", triple])
    subprocess.run(args, cwd=ROOT, env=env, check=True)
    out = ROOT / "target/vibe-runners"
    out.mkdir(parents=True, exist_ok=True)
    for name, triple in TARGETS.items():
        program = "dgl-vibe.exe" if name.startswith("windows-") else "dgl-vibe"
        raw = (target / triple / "vibe" / program).read_bytes()
        dest = out / name
        if not dest.is_file() or dest.read_bytes() != raw:
            with tempfile.NamedTemporaryFile(dir=out, delete=False) as f:
                f.write(raw)
            Path(f.name).replace(dest)
    return str(out)


if __name__ == "__main__":
    print(build())
