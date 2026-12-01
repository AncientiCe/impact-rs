//! A method called on a value a constructor returned, rather than on one whose type is
//! written out ([#27](https://github.com/AncientiCe/impact-rs/issues/27)). Idiomatic Go
//! wires a service up with `w := worker.New(...)` and calls `w.Run(ctx)`, often from a
//! goroutine, and a test calls `New(...).Run(ctx)` straight off the constructor. Neither
//! call site states the receiver's type, so both used to match the method by its bare
//! name only: the `Heuristic` tier whenever another type has a method of that name,
//! which `--min-confidence exact` (or `probable`) hides entirely.
//!
//! `go_constructor_calls` (see `tests/fixtures/go_constructor_calls`) holds both shapes.
//! `cmd/app/main.go` also declares a `Job` with its own `Run`, so the name is ambiguous,
//! and a `report(w io.Writer)` function whose parameter shares the name of `main`'s local
//! `w`: a parameter of one function must not decide what another function's local is.

use std::path::Path;

use assert_cmd::Command;
use serde_json::Value;

fn fixture() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/go_constructor_calls")
}

fn index(project: &Path, cache_dir: &Path) {
    let output = Command::cargo_bin("impact")
        .unwrap()
        .args(["index", project.to_str().unwrap(), "--json"])
        .arg("--cache-dir")
        .arg(cache_dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "impact index failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn change(description: &str) -> Value {
    let project = fixture();
    let cache_dir = tempfile::tempdir().unwrap();
    index(&project, cache_dir.path());

    let output = Command::cargo_bin("impact")
        .unwrap()
        .args(["change", description, "--min-confidence", "exact", "--json"])
        .arg("--project")
        .arg(&project)
        .arg("--cache-dir")
        .arg(cache_dir.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "impact change failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("change --json output should be valid JSON")
}

fn direct_paths(report: &Value) -> Vec<&str> {
    report["direct"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap())
        .collect()
}

/// Both call sites from the issue: the goroutine in `main` calling the local `w`, bound
/// by `w := worker.New(nil)`, and the test chaining `.Run` on `New(nil)` itself. Each
/// resolves through the constructor's package, at `Exact`, and the test is counted.
#[test]
fn calls_on_a_constructor_result_resolve_at_exact_confidence() {
    let report = change("change signature of worker::worker::Worker::Run");

    assert_eq!(
        direct_paths(&report),
        vec![
            "cmd::app::main::main",
            "cmd::app::main::serve",
            "worker::worker_test::TestRun"
        ],
        "w := worker.New(..); w.Run(..) and New(..).Run(..) should both reach Worker::Run \
         at Exact confidence: {report}"
    );
    assert_eq!(
        report["tests"], 1,
        "TestRun should count as an affected test: {report}"
    );
}

/// The other `Run` in the project keeps only its own caller: `main`'s `w.Run` goes to
/// the worker package, not to every method named `Run`.
#[test]
fn a_same_named_method_elsewhere_keeps_only_its_own_callers() {
    let report = change("change signature of cmd::app::main::Job::Run");

    assert_eq!(
        direct_paths(&report),
        vec!["cmd::app::main::runJob"],
        "only runJob calls Job::Run: {report}"
    );
}
