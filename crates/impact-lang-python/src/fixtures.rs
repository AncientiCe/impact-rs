//! What pytest hands a test: for every parameter, the fixture of that name.

use std::collections::HashSet;

use impact_core::receivers::Value;
use tree_sitter::Node;

use crate::references::called;
use crate::types::join;
use crate::values::known;
use crate::{decorator_names, field_text, is_pytest_file, module_prefix, named_children};
use crate::{decorators, python_string_text};

/// The fixtures that pytest has itself.
const BUILTIN: &[&str] = &[
    "cache",
    "capfd",
    "capfdbinary",
    "caplog",
    "capsys",
    "capsysbinary",
    "doctest_namespace",
    "monkeypatch",
    "pytestconfig",
    "pytester",
    "recwarn",
    "request",
    "testdir",
    "tmpdir",
    "tmp_path_factory",
    "tmpdir_factory",
];

/// The fixtures the tests of a file see.
pub(crate) struct Seen {
    module: String,
    /// Those of the file itself.
    own: HashSet<String>,
    /// The modules of the `conftest.py` files that may be above it, the nearest first.
    above: Vec<String>,
}

impl Seen {
    /// `None` for a file without tests.
    pub(crate) fn by(file: &str, root: Node, source: &[u8], module: &str) -> Option<Self> {
        let is_shared = file.rsplit('/').next() == Some("conftest.py");
        if !is_shared && !is_pytest_file(file) {
            return None;
        }
        let mut own = HashSet::new();
        collect(root, source, &mut own);
        let path = module_prefix(file);
        let mut around: Vec<&str> = path.split("::").collect();
        around.pop();
        let mut above = Vec::new();
        loop {
            let one = join(&around.join("::"), "conftest");
            if one != module {
                above.push(one);
            }
            if around.pop().is_none() {
                break;
            }
        }
        Some(Self {
            module: module.to_string(),
            own,
            above,
        })
    }

    /// What a parameter with this name is given.
    pub(crate) fn value(&self, name: &str, is_method: bool) -> Value {
        let mut found = Vec::new();
        if self.own.contains(name) {
            if is_method {
                found.push(Value::Member(Box::new(Value::Own), name.to_string()));
            }
            found.push(Value::In(self.module.clone(), name.to_string()));
        }
        let above = self.above.iter();
        found.extend(above.map(|module| Value::In(module.clone(), name.to_string())));
        let last = match name {
            "tmp_path" => known("Path"),
            _ if BUILTIN.contains(&name) => known("pytest"),
            _ => Value::Unknown,
        };
        let given = found.into_iter().rev().fold(last, |rest, fixture| {
            Value::Either(Box::new(called(fixture)), Box::new(rest))
        });
        // Something else can hand it over as well, like `parametrize`.
        Value::Supposed(Box::new(given))
    }
}

fn collect(node: Node, source: &[u8], found: &mut HashSet<String>) {
    for child in named_children(node) {
        match child.kind() {
            "decorated_definition" => {
                let Some(definition) = child.child_by_field_name("definition") else {
                    continue;
                };
                if decorator_names(definition, source).contains(&"fixture") {
                    let name = given_name(definition, source);
                    let written = field_text(definition, "name", source).map(str::to_string);
                    found.extend(name.or(written));
                }
                collect(definition, source, found);
            }
            "class_definition" | "block" => collect(child, source, found),
            _ => {}
        }
    }
}

/// `client` of `@pytest.fixture(name="client")`.
pub(crate) fn given_name(definition: Node, source: &[u8]) -> Option<String> {
    let calls = decorators(definition).into_iter();
    let given = calls.filter(|c| c.kind() == "call").find_map(|call| {
        let all = call.child_by_field_name("arguments").map(named_children)?;
        all.into_iter()
            .find(|a| field_text(*a, "name", source) == Some("name"))?
            .child_by_field_name("value")
    })?;
    python_string_text(given, source)
}
