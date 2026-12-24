//! A call at the end of a very long chain, as builders and routers have them.

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use serde_json::Value;

fn run(project: &Path, args: &[&str]) -> String {
    let output = Command::cargo_bin("impact")
        .unwrap()
        .current_dir(project)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "impact {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// Following two hundred calls into each other made an index that couldn't be read back.
#[test]
fn a_long_chain_of_calls_doesnt_break_the_index() {
    let project = tempfile::tempdir().unwrap();
    let steps = ".step()".repeat(200);
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"chain\"\nversion = \"0.1.0\"\n".to_string(),
        ),
        (
            "src/lib.rs",
            format!("pub struct Row;\nimpl Row {{\n    pub fn new() -> Row {{ Row }}\n    pub fn step(self) -> Row {{ self }}\n    pub fn finish(self) {{}}\n}}\npub fn go() {{ Row::new(){steps}.finish(); }}\n"),
        ),
        (
            "py.py",
            format!("class Row:\n    def step(self) -> 'Row':\n        return self\n    def finish(self):\n        pass\n\ndef go():\n    Row(){steps}.finish()\n"),
        ),
        (
            "ts.ts",
            format!("export class Row {{ step(): Row {{ return this; }} finish() {{}} }}\nexport function go() {{ new Row(){steps}.finish(); }}\n"),
        ),
        (
            "swift.swift",
            format!("struct Row {{\n    func step() -> Row {{ self }}\n    func finish() {{}}\n}}\nfunc go() {{ Row(){steps}.finish() }}\n"),
        ),
        (
            "cpp.cc",
            format!("struct Row {{ Row step() {{ return *this; }} void finish() {{}} }};\nvoid go() {{ Row(){steps}.finish(); }}\n"),
        ),
        (
            "kt.kt",
            format!("class Row {{\n    fun step(): Row = this\n    fun finish() {{}}\n}}\nfun go() {{ Row(){steps}.finish() }}\n"),
        ),
        (
            "go.go",
            format!("package chain\n\ntype Row struct{{}}\n\nfunc (r Row) step() Row {{ return r }}\nfunc (r Row) finish() {{}}\n\nfunc run() {{ Row{{}}{steps}.finish() }}\n"),
        ),
    ];
    fs::create_dir(project.path().join("src")).unwrap();
    for (name, text) in files {
        fs::write(project.path().join(name), text).unwrap();
    }
    run(project.path(), &["index", "."]);
    let paths = [
        ("Row", "go"),
        ("py::Row", "py::go"),
        ("ts::Row", "ts::go"),
        ("swift::Row", "swift::go"),
        ("cpp::Row", "cpp::go"),
        ("kt::Row", "kt::go"),
        ("go::Row", "go::run"),
    ];
    for (row, caller) in paths {
        let change = format!("change signature of {row}::finish");
        let report = run(project.path(), &["change", &change, "--json"]);
        let report: Value = serde_json::from_str(&report).unwrap();
        let direct = report["direct"].as_array().unwrap();
        let is_there = direct.iter().any(|d| d["path"] == caller);
        assert!(is_there, "{row}: {direct:?}");
    }
}
