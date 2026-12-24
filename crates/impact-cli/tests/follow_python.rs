//! Python's members, followed through the types of what they are used on.

use std::path::Path;

use assert_cmd::Command;
use serde_json::Value;

struct Project {
    cache: tempfile::TempDir,
}

impl Project {
    fn index() -> Self {
        let project = Self {
            cache: tempfile::tempdir().unwrap(),
        };
        project.run(&["index", "."]);
        project
    }

    fn run(&self, args: &[&str]) -> Value {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/python_follow");
        let output = Command::cargo_bin("impact")
            .unwrap()
            .current_dir(root)
            .args(args)
            .args(["--json", "--cache-dir"])
            .arg(self.cache.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "impact {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// What directly depends on the target of `change`, as `path confidence`, without the
    /// module for what is in `uses.py`.
    fn direct(&self, change: &str) -> Vec<String> {
        let report = self.run(&["change", change]);
        let direct = report["direct"].as_array().unwrap();
        let mut found: Vec<String> = direct
            .iter()
            .map(|d| {
                let path = d["path"].as_str().unwrap();
                let path = path.strip_prefix("uses::").unwrap_or(path);
                format!("{path} {}", d["confidence"].as_str().unwrap())
            })
            .collect();
        found.sort();
        found
    }
}

fn assert_direct(project: &Project, change: &str, expected: &[&str]) {
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    assert_eq!(project.direct(change), expected, "{change}");
}

#[test]
fn methods_are_called_on_the_type_that_was_followed() {
    let project = Project::index();
    assert_direct(
        &project,
        "change signature of shop::people::User::greet",
        &[
            "annotated Exact",
            "as_text Exact",
            "awaited Exact",
            "chosen Probable",
            "commented Exact",
            "dynamic Heuristic",
            "generic Exact",
            "listed Exact",
            "looped Exact",
            "shop::cart::find Probable",
            "sorted_by Exact",
            "tests::test_shop::TestLocal::test_own Exact",
            "tests::test_shop::test_owner Probable",
            "through_module Exact",
            "through_property Exact",
            "through_proxy Exact",
            "unknown Heuristic",
            "walrus Exact",
        ],
    );
    assert_direct(
        &project,
        "change signature of shop::people::Firm::greet",
        &[
            "chosen Probable",
            "dynamic Heuristic",
            "narrowed Exact",
            "shop::cart::find Probable",
            "tests::test_shop::test_firm Probable",
            "unknown Heuristic",
            "unpacked Exact",
        ],
    );
    assert_direct(
        &project,
        "change signature of shop::people::Address::label",
        &["field_chain Exact"],
    );
    assert_direct(
        &project,
        "change signature of shop::people::Firm::label",
        &["either Exact"],
    );
    assert_direct(
        &project,
        "change signature of shop::people::Color::label",
        &["colored Exact"],
    );
}

#[test]
fn names_given_out_and_second_names_are_uses() {
    let project = Project::index();
    assert_direct(
        &project,
        "change signature of shop::cart::opened",
        &["in_context Exact", "shop::cart::<module> Exact"],
    );
    assert_direct(
        &project,
        "change signature of shop::cart::Log::write",
        &["shop::cart::Log Exact"],
    );
    // Through `from .parts import *`.
    assert_direct(
        &project,
        "change signature of kit::parts::build",
        &["kit::<module> Exact"],
    );
    assert_direct(&project, "change signature of kit::parts::Part::build", &[]);
}

#[test]
fn inherited_and_overridden_methods_are_told_apart() {
    let project = Project::index();
    assert_direct(
        &project,
        "change signature of shop::cart::Cart::close",
        &[
            "in_context Exact",
            "in_with Exact",
            "proxied Exact",
            // What `Store.__exit__` closes may be a cart.
            "shop::base::Store::__exit__ Probable",
        ],
    );
    assert_direct(
        &project,
        "change signature of shop::base::Store::close",
        &[
            "Special::run Exact",
            "shop::base::Store::__exit__ Exact",
            "shop::cart::Cart::close Exact",
        ],
    );
    assert_direct(
        &project,
        "change signature of shop::cart::Log::close",
        &[
            "Special::run Exact",
            "made Exact",
            "narrowed Exact",
            "set_twice Exact",
            "shop::cart::Cart::close Exact",
        ],
    );
    assert_direct(
        &project,
        "change signature of shop::cart::Counter::close",
        &[],
    );
}

#[test]
fn fields_lead_to_what_reads_and_writes_them() {
    let project = Project::index();
    assert_direct(
        &project,
        "remove field User.email",
        &[
            "built Exact",
            "read Exact",
            "shop::people::User::greet Exact",
        ],
    );
    assert_direct(
        &project,
        "remove field Firm.email",
        &[
            "shop::people::Firm::__init__ Exact",
            "shop::people::Firm::greet Exact",
            "write Exact",
        ],
    );
    assert_direct(
        &project,
        "remove field Firm.owner",
        &["field_chain Exact", "shop::people::Firm::__init__ Exact"],
    );
    assert_direct(&project, "remove variant Color::RED", &["colored Exact"]);
}
