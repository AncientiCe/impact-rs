//! What members are used on is followed to its type in TypeScript, and fields are indexed.

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use serde_json::Value;

struct Project {
    root: PathBuf,
    cache: tempfile::TempDir,
}

impl Project {
    fn index() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ts_follow");
        let project = Self {
            root,
            cache: tempfile::tempdir().unwrap(),
        };
        project.run(&["index", project.root.to_str().unwrap()]);
        project
    }

    fn run(&self, args: &[&str]) -> Value {
        let output = Command::cargo_bin("impact")
            .unwrap()
            .current_dir(&self.root)
            .args(args)
            .arg("--json")
            .arg("--cache-dir")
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

    /// The functions in `uses.ts` that a change reaches directly, with this confidence.
    fn users(&self, change: &str, confidence: &str) -> Vec<String> {
        let report = self.run(&["change", change]);
        let mut found: Vec<String> = report["direct"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["confidence"] == confidence)
            .filter_map(|d| d["path"].as_str().unwrap().strip_prefix("uses::"))
            .map(str::to_string)
            .collect();
        found.sort();
        found
    }
}

#[test]
fn calls_go_to_the_type_they_are_made_on() {
    let project = Project::index();
    let of_user = [
        "annotated",
        "awaited",
        "boxed",
        "chained",
        "destructured",
        "handed",
        "inferred",
        "listed",
        "loadHere",
        "loadLater",
        "loadWhole",
        "looped",
        "mapped",
        "maybe",
        "promised",
        "registers",
        "returned",
        "some",
        "stated",
        "typed",
        "viaImportedModule",
        "viaNamespace",
    ];
    let user = "change signature of shop::User::greet";
    let firm = "change signature of shop::Firm::greet";
    assert_eq!(project.users(user, "Exact"), of_user);
    assert_eq!(
        project.users(firm, "Exact"),
        ["narrowed", "ofDefault", "passedOn"]
    );
    // It can be either.
    assert_eq!(project.users(user, "Probable"), ["either"]);
    assert_eq!(project.users(firm, "Probable"), ["either"]);
    // Only what nothing is known about is still guessed, and neither what has another type
    // nor a local function of the same name.
    assert_eq!(project.users(user, "Heuristic"), ["unknown"]);
    assert_eq!(project.users(firm, "Heuristic"), ["unknown"]);
}

#[test]
fn a_type_and_a_value_can_share_a_name() {
    let project = Project::index();
    let made = "change signature of shop::Factory::make";
    assert_eq!(project.users(made, "Exact"), ["closing"]);
    let close = "change signature of shop::Handle::close";
    assert_eq!(project.users(close, "Exact"), ["closing"]);
}

#[test]
fn a_call_through_this_keeps_the_type_it_was_made_on() {
    let project = Project::index();
    let shout = "change signature of shop::LoudBuilder::shout";
    assert_eq!(project.users(shout, "Exact"), ["chained"]);
}

#[test]
fn a_method_of_an_object_is_that_of_the_type_it_has_to_have() {
    let project = Project::index();
    let declared = "change signature of shop::Greeter::welcome";
    assert_eq!(project.users(declared, "Exact"), ["welcomes"]);
    let implemented = "change signature of shop::welcome";
    assert_eq!(project.users(implemented, "Probable"), ["welcomes"]);
}

/// Only what uses this field, not everything that uses its type.
#[test]
fn removing_a_field_reaches_what_uses_it() {
    let project = Project::index();
    let email = ["reads", "readsNested", "takesApart", "writes"];
    assert_eq!(project.users("remove field User.email", "Exact"), email);
    assert_eq!(
        project.users("remove field Firm.email", "Exact"),
        ["readsFirm"]
    );
    assert_eq!(
        project.users("remove field Shop.owner", "Exact"),
        ["readsNested"]
    );
    assert_eq!(
        project.users("remove field Order.buyer", "Exact"),
        ["destructured", "makes"]
    );
    assert_eq!(project.users("remove variant Color::Red", "Exact"), ["red"]);
}

#[test]
fn what_a_module_loaded_later_has_is_found() {
    let project = Project::index();
    let users = project.users("change signature of shop::makeUser", "Exact");
    for user in ["loadHere", "loadLater", "loadWhole"] {
        assert!(users.iter().any(|u| u == user), "{user}: {users:?}");
    }
}
