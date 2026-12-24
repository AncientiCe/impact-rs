//! What a file has under the names it imports.

use std::collections::HashMap;

use tree_sitter::Node;

use crate::imports::resolve_specifier;
use crate::{find_child_of_kind, ts_string_text, TsAdapter};

#[derive(Debug, Clone)]
pub(crate) enum Imported {
    /// What a module of the project has under a name.
    Name(String, String),
    /// The whole module.
    Module(String),
    /// Something of a package that isn't in the project.
    Outside(String),
    /// Something of which can't be told where it is from.
    Unclear,
}

pub(crate) struct Names {
    module: String,
    imported: HashMap<String, Imported>,
}

impl Names {
    pub(crate) fn new(
        root: Node,
        source: &[u8],
        file_path: &str,
        module: &str,
        adapter: &TsAdapter,
    ) -> Self {
        let mut found = Self {
            module: module.to_string(),
            imported: HashMap::new(),
        };
        let mut cursor = root.walk();
        for statement in root.children(&mut cursor) {
            let clause = find_child_of_kind(statement, "import_clause");
            let specifier = statement.child_by_field_name("source");
            let specifier = specifier.and_then(|s| ts_string_text(s, source));
            if let (Some(clause), Some(specifier)) = (clause, specifier) {
                let module = resolve_specifier(file_path, &specifier, &adapter.path_aliases);
                let is_outside = adapter.is_outside(&specifier);
                let of = |name: Option<&str>| match (&module, name) {
                    (Some(module), Some(name)) => Imported::Name(module.clone(), name.to_string()),
                    (Some(module), None) => Imported::Module(module.clone()),
                    (None, name) if is_outside => {
                        Imported::Outside(format!("{specifier}::{}", name.unwrap_or("*")))
                    }
                    _ => Imported::Unclear,
                };
                found.read(clause, source, &of);
            }
        }
        found
    }

    fn read(&mut self, clause: Node, source: &[u8], of: &dyn Fn(Option<&str>) -> Imported) {
        let text = |node: Node| node.utf8_text(source).unwrap_or_default().to_string();
        let mut cursor = clause.walk();
        for child in clause.named_children(&mut cursor) {
            match child.kind() {
                "identifier" => {
                    self.imported.insert(text(child), of(Some("default")));
                }
                "namespace_import" => {
                    if let Some(name) = child.named_child(0) {
                        self.imported.insert(text(name), of(None));
                    }
                }
                "named_imports" => {
                    let mut inner = child.walk();
                    for specifier in child.named_children(&mut inner) {
                        let Some(name) = specifier.child_by_field_name("name") else {
                            continue;
                        };
                        let local = specifier.child_by_field_name("alias").unwrap_or(name);
                        self.imported.insert(text(local), of(Some(&text(name))));
                    }
                }
                _ => {}
            }
        }
    }

    /// The module path of the file itself.
    pub(crate) fn module(&self) -> &str {
        &self.module
    }

    pub(crate) fn imported(&self, name: &str) -> Option<Imported> {
        self.imported.get(name).cloned()
    }
}
