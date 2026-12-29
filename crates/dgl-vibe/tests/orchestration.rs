//! Exercise the real runner binary with an offline, temporary CLI installation.
#![cfg(unix)]

fn benchmark(args: &[&str]) {
    let mut cmd = std::process::Command::new("python3");
    cmd.args(["-I", "tests/benchmark.py", env!("CARGO_BIN_EXE_dgl-vibe")]);
    assert!(cmd.args(args).status().unwrap().success());
}

#[test]
fn orchestration() {
    if let Ok(repeats) = std::env::var("DGL_BENCH_REPEATS") {
        benchmark(&["--repeat", &repeats]);
    } else {
        benchmark(&["--case", "direct"]);
    }
}

/// Uncommitted results of earlier tasks reach isolated parallel ones in a real repository.
#[test]
fn a_graph_in_a_repository() {
    benchmark(&["--case", "graph", "--git", "--sync-graph"]);
}

/// Independent 20-scenario end-to-end regression suite with real Git and sync barriers.
#[test]
fn twenty_scenario_regression_suite() {
    let mut cmd = std::process::Command::new("python3");
    cmd.args([
        "-I",
        "tests/verify_scenarios.py",
        env!("CARGO_BIN_EXE_dgl-vibe"),
        "--jobs",
        "4",
        "--delay",
        "60",
    ]);
    assert!(cmd.status().unwrap().success());
}
