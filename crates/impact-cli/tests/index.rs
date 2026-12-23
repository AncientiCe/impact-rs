use std::path::Path;

use assert_cmd::Command;
use serde_json::Value;

fn fixture_path() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/toy_crate")
}

fn run_index(cache_dir: &Path) -> Value {
    let output = Command::cargo_bin("impact")
        .unwrap()
        .args(["index", fixture_path().to_str().unwrap(), "--json"])
        .arg("--cache-dir")
        .arg(cache_dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "impact index failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("index --json output should be valid JSON")
}

/// `toy_crate/src/lib.rs` has exactly 7 symbols, hand-counted from the source:
/// PaymentService (struct), PaymentService::charge (method), validate (fn),
/// PaymentStatus (enum) plus its two variants Pending and Failed (indexed individually
/// so `--change "remove variant PaymentStatus::Failed"` has something to resolve
/// against), Chargeable (trait).
#[test]
fn indexes_toy_crate_and_reports_symbol_count() {
    let cache_dir = tempfile::tempdir().unwrap();

    let stats = run_index(cache_dir.path());

    assert_eq!(stats["files_indexed"], 1);
    assert_eq!(stats["files_skipped"], 0);
    assert_eq!(stats["symbols_indexed"], 7);
}

#[test]
fn second_run_against_unchanged_fixture_is_skipped() {
    let cache_dir = tempfile::tempdir().unwrap();

    let first = run_index(cache_dir.path());
    assert_eq!(first["files_indexed"], 1);

    let second = run_index(cache_dir.path());
    assert_eq!(second["files_indexed"], 0);
    assert_eq!(second["files_skipped"], 1);
    assert_eq!(second["symbols_indexed"], 0);
}

/// Latin-1 comments, or a test file that is deliberately broken, don't keep the rest of the
/// project from being indexed: what can be read of the file is.
#[test]
fn a_file_that_is_not_utf8_is_still_indexed() {
    let project = tempfile::tempdir().unwrap();
    std::fs::write(
        project.path().join("latin.py"),
        b"# caf\xe9\ndef brew():\n    return 1\n",
    )
    .unwrap();
    std::fs::write(
        project.path().join("shop.py"),
        "from latin import brew\n\n\ndef serve():\n    return brew()\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        let output = Command::cargo_bin("impact")
            .unwrap()
            .args(args)
            .current_dir(project.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    assert_eq!(run(&["index", ".", "--json"])["files_indexed"], 2);
    assert_eq!(
        run(&["query", "latin.py", "--json"])["direct"][0]["path"],
        "shop::serve"
    );
}
