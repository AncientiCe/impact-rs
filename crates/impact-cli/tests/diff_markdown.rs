use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::str::contains;

fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Indexes `project` and returns what `impact diff --markdown <extra>` prints for `diff`.
fn markdown(project: &Path, diff: &str, extra: &[&str]) -> String {
    let cache_dir = tempfile::tempdir().unwrap();
    Command::cargo_bin("impact")
        .unwrap()
        .arg("index")
        .arg(project)
        .arg("--cache-dir")
        .arg(cache_dir.path())
        .assert()
        .success();
    let output = Command::cargo_bin("impact")
        .unwrap()
        .args(["diff", "--markdown"])
        .args(extra)
        .arg("--project")
        .arg(project)
        .arg("--cache-dir")
        .arg(cache_dir.path())
        .write_stdin(diff)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "impact diff --markdown failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// Touches the body of `repo::save_payment` in the `contracts` fixture, whose callers,
/// route, event, table and tests are hand-traced in `contracts.rs`.
const SAVE_PAYMENT_DIFF: &str = "--- a/src/repo.rs\n\
+++ b/src/repo.rs\n\
@@ -3 +3 @@\n\
-    false\n\
+    true\n";

#[test]
fn markdown_lists_callers_contracts_and_tests() {
    let report = markdown(&fixture_path("contracts"), SAVE_PAYMENT_DIFF, &[]);

    assert_eq!(
        report,
        "\
## Impact report

| Direct callers | Indirect callers | API routes | Events | Database tables | Affected tests |
|---:|---:|---:|---:|---:|---:|
| 2 | 1 | 1 | 1 | 1 | 2 |

### API routes

- `POST /payments`

### Events

- `PaymentCreated`

### Database tables

- `payments`

### Direct callers

- `handlers::PaymentHandler::create_payment_route` (`src/handlers.rs:6`)
- `repo::save_payment_persists` (`src/repo.rs:7`)

<details>
<summary>Indirect callers (1)</summary>

- `e2e_tests::creates_payment_route_end_to_end` (`src/e2e_tests.rs:4`)

</details>

<details>
<summary>Affected tests (2)</summary>

- `e2e_tests::creates_payment_route_end_to_end` (`src/e2e_tests.rs:4`)
- `repo::save_payment_persists` (`src/repo.rs:7`)

</details>

`impact` only sees calls written out in the source, so a short report doesn't prove nothing else is affected.
"
    );
}

/// Nothing calls into `order.rs`, so the report says so in a sentence rather than
/// printing a table of zeros.
#[test]
fn markdown_says_when_nothing_is_affected() {
    let diff = "--- a/src/order.rs\n+++ b/src/order.rs\n@@ -8 +8 @@\n-a\n+b\n";
    let report = markdown(&fixture_path("multi_file"), diff, &[]);

    assert_eq!(
        report,
        "\
## Impact report

No callers, API routes, events, database tables or tests found for the changed lines.

`impact` only sees calls written out in the source, so a short report doesn't prove nothing else is affected.
"
    );
}

/// GitHub rejects comments over 65,536 characters, so long lists are cut, with the
/// number left out stated. The count in the table stays the real one.
#[test]
fn markdown_caps_long_lists_and_says_how_many_are_hidden() {
    let project = tempfile::tempdir().unwrap();
    let src = project.path().join("src");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(
        project.path().join("Cargo.toml"),
        "[package]\nname = \"fanout\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    let mut code = String::from("pub fn shared_helper() -> bool {\n    true\n}\n");
    for i in 0..30 {
        code.push_str(&format!(
            "pub fn caller_{i:02}() -> bool {{\n    shared_helper()\n}}\n"
        ));
    }
    std::fs::write(src.join("lib.rs"), code).unwrap();

    let diff = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -2 +2 @@\n-    false\n+    true\n";
    let report = markdown(project.path(), diff, &[]);

    assert!(report.contains("| 30 | 0 | 0 | 0 | 0 | 0 |"), "{report}");
    assert!(report.contains("caller_24"), "{report}");
    assert!(!report.contains("caller_25"), "{report}");
    assert!(report.contains("- …and 5 more\n"), "{report}");
}

/// A route path is copied from the source under review. A backtick or line break in one
/// must not end its code span, or a pull request could inject markup or mentions into
/// the comment.
#[test]
fn markdown_keeps_source_text_inside_its_code_span() {
    let project = tempfile::tempdir().unwrap();
    std::fs::write(
        project.path().join("app.py"),
        "from fastapi import FastAPI\n\napp = FastAPI()\n\n\n@app.get(\"/a` @someone `b\")\ndef handler():\n    return 1\n",
    )
    .unwrap();

    let diff = "--- a/app.py\n+++ b/app.py\n@@ -8 +8 @@\n-    return 0\n+    return 1\n";
    let report = markdown(project.path(), diff, &[]);

    assert!(report.contains("- `GET /a' @someone 'b`\n"), "{report}");
}

#[test]
fn markdown_cannot_be_combined_with_other_formats() {
    for other in ["--json", "--summary"] {
        Command::cargo_bin("impact")
            .unwrap()
            .args(["diff", "--markdown", other])
            .assert()
            .failure()
            .stderr(contains("cannot be used with"));
    }
}
