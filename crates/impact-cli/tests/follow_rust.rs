//! Calls and fields of Rust code that only lead somewhere once the type of what stands in
//! front of them is known.

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use serde_json::Value;

struct Project {
    root: PathBuf,
    cache: tempfile::TempDir,
}

impl Project {
    fn index(name: &str) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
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

    /// The direct dependents a change has, with how sure each is.
    fn direct(&self, change: &str) -> Vec<(String, String)> {
        let report = self.run(&["change", change]);
        let direct = report["direct"].as_array().unwrap().iter();
        let mut found: Vec<(String, String)> = direct
            .map(|d| {
                let text = |key: &str| d[key].as_str().unwrap().to_string();
                (text("path"), text("confidence"))
            })
            .collect();
        found.sort();
        found
    }
}

fn all(confidence: &str, paths: &[&str]) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = paths
        .iter()
        .map(|path| (path.to_string(), confidence.to_string()))
        .collect();
    all.sort();
    all
}

#[test]
fn a_method_is_that_of_the_type_it_is_called_on() {
    let project = Project::index("rust_follow");
    let users = [
        "a_block",
        "a_function_in_a_field",
        "awaited",
        "carried",
        "dereferenced",
        "field",
        "generic",
        "handed",
        "handed_by_bound",
        "if_let",
        "in_a_closure",
        "in_a_loop",
        "in_a_macro",
        "iterated",
        "let_else",
        "locked",
        "mapped",
        "of_a_map",
        "of_an_option",
        "shared",
    ];
    let users = users.map(|name| format!("uses::{name}"));
    let users: Vec<&str> = users.iter().map(String::as_str).collect();
    assert_eq!(
        project.direct("change signature of row::Row::scan"),
        all("Exact", &users)
    );
    for unused in ["row::Other::scan", "row::Other::len", "row::Row::next"] {
        assert_eq!(
            project.direct(&format!("change signature of {unused}")),
            [],
            "{unused}"
        );
    }
}

#[test]
fn a_method_in_another_file_than_its_type_is_found() {
    let project = Project::index("rust_follow");
    assert_eq!(
        project.direct("change signature of store::reading::Store::first"),
        all(
            "Exact",
            &[
                "store::reading::Store::owned",
                "uses::a_block",
                "uses::let_else"
            ]
        )
    );
}

#[test]
fn methods_of_traits_are_found_through_types_and_bounds() {
    let project = Project::index("rust_follow");
    assert_eq!(
        project.direct("change signature of traits::Labeled::label"),
        all("Exact", &["traits::bounded", "traits::provided"])
    );
    let mut named = all("Probable", &["traits::T::shout", "traits::any"]);
    assert_eq!(
        project.direct("change signature of traits::Other::name"),
        named
    );
    // `Other` has no label.
    named.extend(all("Probable", &["traits::Labeled::label"]));
    named.extend(all("Exact", &["traits::implemented"]));
    named.sort();
    assert_eq!(
        project.direct("change signature of traits::Row::name"),
        named
    );
    assert_eq!(
        project.direct("change signature of traits::T::shout"),
        all("Probable", &["traits::blanket"])
    );
}

#[test]
fn removing_a_field_reaches_what_uses_it() {
    let project = Project::index("rust_follow");
    let users = |field: &str| project.direct(&format!("remove field {field}"));
    let of_email = [
        "made",
        "nested",
        "printed",
        "taken_apart",
        "typed",
        "written",
    ];
    let of_email = of_email.map(|name| format!("fields::{name}"));
    let of_email: Vec<&str> = of_email.iter().map(String::as_str).collect();
    assert_eq!(users("User.email"), all("Exact", &of_email));
    assert_eq!(
        users("fields::User.name"),
        all("Exact", &["fields::made", "fields::other"])
    );
    assert_eq!(users("Firm.email"), all("Exact", &["fields::firm"]));
    assert_eq!(users("Shop.owner"), all("Exact", &["fields::nested"]));
    assert_eq!(
        project.direct("change signature of fields::User::name"),
        all("Exact", &["fields::calls"])
    );
}

#[test]
fn what_other_crates_have_a_part_in_is_not_lost() {
    let project = Project::index("rust_follow");
    let users = |of: &str| project.direct(&format!("change signature of outside::{of}"));
    assert_eq!(
        users("Door::open"),
        all("Exact", &["outside::through_another_name"])
    );
    assert_eq!(
        users("Reason::is_fatal"),
        all("Exact", &["outside::carried_by_a_case"])
    );
    assert_eq!(
        users("Tap::drip"),
        all("Exact", &["outside::through_what_every_type_gets"])
    );
    assert_eq!(
        users("Steps::wrapped"),
        all("Probable", &["outside::after_a_made_method"])
    );
}

#[test]
fn what_is_not_known_is_not_taken_for_the_unit_type() {
    let project = Project::index("rust_follow");
    let users = project.direct("change signature of outside::()::render");
    let certain: Vec<_> = users.iter().filter(|(_, tier)| tier == "Exact").collect();
    assert_eq!(certain, [&("outside::nothing".into(), "Exact".into())]);
}
