use std::path::Path;

use assert_cmd::Command;
use serde_json::Value;

fn fixture_path() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rust_axum_app_state")
}

fn run(args: &[&str]) -> Value {
    let cache_dir = tempfile::tempdir().unwrap();
    let indexed = Command::cargo_bin("impact")
        .unwrap()
        .args(["index", fixture_path().to_str().unwrap(), "--json"])
        .arg("--cache-dir")
        .arg(cache_dir.path())
        .output()
        .unwrap();
    assert!(
        indexed.status.success(),
        "impact index failed: {}",
        String::from_utf8_lossy(&indexed.stderr)
    );
    let output = Command::cargo_bin("impact")
        .unwrap()
        .args(args)
        .arg("--json")
        .arg("--project")
        .arg(fixture_path())
        .arg("--cache-dir")
        .arg(cache_dir.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "impact {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("--json output should be valid JSON")
}

fn direct_paths(report: &Value) -> Vec<String> {
    let mut paths: Vec<String> = report["direct"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap().to_string())
        .collect();
    paths.sort();
    paths
}

/// Every `.route(..)` in one `Router::new().route(..).route(..).with_state(..)` chain is
/// a registration, not only the outermost call of the chain, and a verb spelled with its
/// path (`axum::routing::put(..)`) is still a verb (GitHub issue #26).
#[test]
fn every_route_in_a_chained_router_is_reported() {
    let report = run(&["query", "src/service.rs"]);
    assert_eq!(
        report["api"],
        serde_json::json!([
            "GET /health",
            "GET /v1/lookup",
            "POST /v1/search",
            "PUT /v1/rebuild"
        ])
    );
}

/// `s.semantic.search(..)` inside a closure handed to a blocking helper resolves through
/// the declared type of the `semantic` field (`semantic::Engine`), so the handler stays a
/// caller even with only probable-or-better edges shown, and its route comes with it.
#[test]
fn method_on_an_app_state_field_reaches_the_handler_and_its_route() {
    let report = run(&[
        "change",
        "change signature of Engine::search",
        "--min-confidence",
        "probable",
    ]);
    let direct = direct_paths(&report);
    assert!(
        direct.iter().any(|p| p == "service::search"),
        "expected the search handler among {direct:?}"
    );
    assert_eq!(report["api"], serde_json::json!(["POST /v1/search"]));
}

/// The field's type narrows the match: `Catalog::search` shares the method name, but
/// only the lookup handler calls it through the `catalog` field.
#[test]
fn field_type_keeps_a_same_named_method_on_another_type_apart() {
    let report = run(&[
        "change",
        "change signature of Catalog::search",
        "--min-confidence",
        "probable",
    ]);
    let direct = direct_paths(&report);
    assert!(
        direct.iter().any(|p| p == "service::lookup"),
        "expected the lookup handler among {direct:?}"
    );
    assert!(
        direct.iter().any(|p| p == "service::rebuild"),
        "expected the rebuild handler among {direct:?}"
    );
    assert!(
        !direct.iter().any(|p| p == "service::search"),
        "the search handler does not call Catalog::search, got {direct:?}"
    );
    assert_eq!(
        report["api"],
        serde_json::json!(["GET /v1/lookup", "PUT /v1/rebuild"])
    );
}
