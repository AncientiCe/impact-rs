//! What a file's `import` statements and its own top level say about the names in it.

use std::collections::{HashMap, HashSet};

use impact_core::{EdgeKind, FileScope, RefDecl, RefTarget, MODULE_SCOPE};
use tree_sitter::Node;

use crate::{bound_names, field_text, find_child_of_kind, is_nesting, join_path};

/// The names of a file.
pub(crate) struct Names {
    pub(crate) scope: FileScope,
    /// Those that are modules, by what `import` wrote.
    modules: HashMap<String, String>,
    /// Those the file's own top level binds.
    own: HashSet<String>,
    /// Whether there is a `from a import *`.
    pub(crate) has_wildcard: bool,
    /// What it imports and so has for others to import: the name, the module and the name there.
    passed_on: Vec<(String, String, String)>,
}

/// What a name that is no local variable stands for.
pub(crate) enum Meaning<'n> {
    Module(&'n str),
    /// What the module has under this name, which can be a module as well.
    Import(String, &'n str),
    /// Something of the file itself.
    Own,
    /// Python's own, if it has something of this name.
    Builtin,
    Unknown,
}

impl Names {
    pub(crate) fn passed_on(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        let own = self.scope.module();
        // A package's module isn't something the package only passes on.
        let others = self.passed_on.iter().filter(move |(_, m, _)| m != own);
        others.map(|(name, module, original)| (&**name, &**module, &**original))
    }

    fn pass_on(&mut self, name: &str, module: &str, original: &str) {
        let all = [name, module, original].map(str::to_string);
        self.passed_on.push(all.into());
        self.modules.remove(name);
    }

    fn declare(&mut self, name: &str) {
        self.scope.declare_local(name);
        self.own.insert(name.to_string());
    }

    pub(crate) fn meaning<'n>(&'n self, name: &'n str) -> Meaning<'n> {
        if let Some(module) = self.modules.get(name) {
            return Meaning::Module(module);
        }
        match self.scope.qualified(name) {
            RefTarget::Module(module) if module != self.scope.module() => {
                Meaning::Import(module, self.scope.original_name(name))
            }
            _ if self.own.contains(name) => Meaning::Own,
            RefTarget::Module(module) => Meaning::Import(module, self.scope.original_name(name)),
            _ if self.has_wildcard => Meaning::Unknown,
            _ => Meaning::Builtin,
        }
    }
}

/// Whether the file is a package's `__init__.py`, whose imports are what the package offers
/// under its own name.
pub(crate) fn is_package_init(rel_path: &str) -> bool {
    rel_path == "__init__.py" || rel_path.ends_with("/__init__.py")
}

/// The path relative imports in a file are resolved against: its module path, except that a
/// package's `__init__.py`, whose module path is the package's own, still counts as a file
/// *in* the package. `from .orders import Order` there means the package's `orders`.
pub(crate) fn importer_path(rel_path: &str, prefix: &str) -> String {
    if is_package_init(rel_path) {
        join_path(prefix, "__init__")
    } else {
        prefix.to_string()
    }
}

/// Reads this file's `import` statements and its own top-level definitions into a
/// `FileScope`.
///
/// A name that no import introduces and this file doesn't define is `Opaque`: Python
/// requires an import to reach another module, so the absence of one is real evidence
/// that a same-named function elsewhere in the project isn't the target.
///
/// An import further down — inside a function, or under `if TYPE_CHECKING:` — counts for the
/// whole file as well.
pub(crate) fn build_scope(root: Node, source: &[u8], prefix: &str, importer: &str) -> Names {
    let mut scope = Names {
        scope: FileScope::new(prefix, RefTarget::Opaque),
        modules: HashMap::new(),
        own: HashSet::new(),
        has_wildcard: false,
        passed_on: Vec::new(),
    };
    collect_nested_imports(root, source, importer, &mut scope);
    // What a function imports is only its own.
    scope.passed_on.clear();
    collect_declared(root, source, importer, &mut scope);
    scope
}

/// The names the module's own top level binds, also under an `if` or a `try`.
fn collect_declared(node: Node, source: &[u8], importer: &str, names: &mut Names) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        let declared = match child.kind() {
            "import_from_statement" => {
                collect_from_import(child, source, importer, names);
                None
            }
            "import_statement" => {
                collect_plain_import(child, source, names);
                None
            }
            "function_definition" | "class_definition" => field_text(child, "name", source),
            // `@app.route(...)` and friends wrap the definition one level down.
            "decorated_definition" => child
                .child_by_field_name("definition")
                .and_then(|definition| field_text(definition, "name", source)),
            "expression_statement" => {
                let assignment = find_child_of_kind(child, "assignment");
                let left = assignment.and_then(|a| a.child_by_field_name("left"));
                for name in left
                    .map(|left| bound_names(left, source))
                    .unwrap_or_default()
                {
                    names.declare(name);
                }
                None
            }
            "type_alias_statement" => child
                .child_by_field_name("left")
                .and_then(|left| left.utf8_text(source).ok())
                .and_then(|left| left.split('[').next()),
            _ if is_nesting(child) => {
                collect_declared(child, source, importer, names);
                None
            }
            _ => None,
        };
        if let Some(name) = declared {
            names.declare(name);
        }
    }
}

/// `from a.util import camelize_order`, `from . import helpers`, `from .util import *`.
fn collect_from_import(statement: Node, source: &[u8], prefix: &str, scope: &mut Names) {
    let Some(module) = statement
        .child_by_field_name("module_name")
        .and_then(|m| python_module_path(m, source, prefix))
    else {
        return;
    };

    let mut cursor = statement.walk();
    let mut names = Vec::new();
    let mut wildcard = false;
    for child in statement.children(&mut cursor) {
        match child.kind() {
            "wildcard_import" => wildcard = true,
            "dotted_name" | "aliased_import" => names.push(child),
            _ => {}
        }
    }
    if wildcard {
        scope.has_wildcard = true;
        scope.scope.add_wildcard(module);
        return;
    }
    // The first `dotted_name` is the module itself, not an imported name.
    let module_name = statement.child_by_field_name("module_name");
    for name in names {
        if Some(name) == module_name {
            continue;
        }
        match name.kind() {
            "aliased_import" => {
                if let (Some(alias), Some(original)) = (
                    field_text(name, "alias", source),
                    field_text(name, "name", source),
                ) {
                    let original = original.replace('.', "::");
                    scope.pass_on(alias, &module, &original);
                    scope.scope.add_aliased_import(alias, original, &module);
                }
            }
            _ => {
                if let Ok(local) = name.utf8_text(source) {
                    scope.pass_on(local, &module, local);
                    scope.scope.add_import(local, &module);
                }
            }
        }
    }
}

/// `import a.util` / `import a.util as helpers` — binds the name a call site would write
/// in front of the dot (`a.util.f()` writes `a`; the alias form writes `helpers`).
fn collect_plain_import(statement: Node, source: &[u8], scope: &mut Names) {
    let mut cursor = statement.walk();
    for child in statement.children(&mut cursor) {
        match child.kind() {
            "dotted_name" => {
                if let Ok(text) = child.utf8_text(source) {
                    if let Some(head) = text.split('.').next() {
                        scope.modules.insert(head.to_string(), head.to_string());
                        scope.scope.add_import(head, head);
                    }
                }
            }
            "aliased_import" => {
                let module = child
                    .child_by_field_name("name")
                    .and_then(|n| n.utf8_text(source).ok())
                    .map(|text| text.replace('.', "::"));
                if let (Some(alias), Some(module)) = (field_text(child, "alias", source), module) {
                    scope.modules.insert(alias.to_string(), module.clone());
                    scope.scope.add_import(alias, module);
                }
            }
            _ => {}
        }
    }
}

/// Turns an import's module reference into this adapter's `::` module path, resolving the
/// leading dots of a relative import against the importing file's own package — one dot
/// is that package, each further dot climbs one level out.
///
/// `prefix` is the importing file's path as `importer_path` gives it.
fn python_module_path(node: Node, source: &[u8], prefix: &str) -> Option<String> {
    if node.kind() == "relative_import" {
        let mut package: Vec<&str> = prefix.split("::").filter(|s| !s.is_empty()).collect();
        // The file's own module segment isn't part of its package.
        package.pop();

        let text = node.utf8_text(source).ok()?;
        let dots = text.chars().take_while(|c| *c == '.').count();
        for _ in 1..dots {
            package.pop();
        }
        let mut segments: Vec<String> = package.into_iter().map(str::to_string).collect();
        let tail = text.trim_start_matches('.');
        if !tail.is_empty() {
            segments.extend(tail.split('.').map(str::to_string));
        }
        return Some(segments.join("::"));
    }
    Some(node.utf8_text(source).ok()?.replace('.', "::"))
}

/// Every import below the top level, recorded first so a top-level one of the same name
/// replaces it.
fn collect_nested_imports(node: Node, source: &[u8], prefix: &str, scope: &mut Names) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "import_from_statement" => collect_from_import(child, source, prefix, scope),
            "import_statement" => collect_plain_import(child, source, scope),
            _ => collect_nested_imports(child, source, prefix, scope),
        }
    }
}

/// What a package offers under its own name: everything its `__init__.py` imports from
/// elsewhere, in the form the linker follows an import through (see `Reexports` in
/// `impact_core::linker`). Always spelled `a as b`, so it stays a signpost: importing the
/// package doesn't make its `__init__.py` a user of everything it passes on.
pub(crate) fn package_reexports(
    root: Node,
    source: &[u8],
    prefix: &str,
    importer: &str,
) -> Vec<RefDecl> {
    let from = join_path(prefix, MODULE_SCOPE);
    let mut out = Vec::new();
    let mut cursor = root.walk();
    for statement in root.children(&mut cursor) {
        if statement.kind() != "import_from_statement" {
            continue;
        }
        let module_node = statement.child_by_field_name("module_name");
        let Some(module) = module_node.and_then(|m| python_module_path(m, source, importer)) else {
            continue;
        };
        let mut inner = statement.walk();
        for name in statement.named_children(&mut inner) {
            let spelled = match name.kind() {
                "wildcard_import" => Some("*".to_string()),
                "dotted_name" if Some(name) != module_node => {
                    name.utf8_text(source).ok().map(|n| format!("{n} as {n}"))
                }
                "aliased_import" => field_text(name, "name", source)
                    .zip(field_text(name, "alias", source))
                    .map(|(original, alias)| format!("{original} as {alias}")),
                _ => None,
            };
            if let Some(to_name) = spelled {
                out.push(RefDecl {
                    from_qualified_path: from.clone(),
                    to_name,
                    kind: EdgeKind::Imports,
                    to_target: RefTarget::Module(module.clone()),
                });
            }
        }
    }
    out
}

/// One `Imports` reference per top-level `import a.b` / `from a.b import x` in this module,
/// from this module's scope to `a.b`'s — importing a module runs its top level (see
/// `MODULE_SCOPE`). Only top-level statements: an import inside a function runs when the
/// function does, and one under `if TYPE_CHECKING:` never runs at all. A module outside
/// this project has no module scope here to point at, so the linker drops it.
pub(crate) fn module_imports(
    root: Node,
    source: &[u8],
    prefix: &str,
    importer: &str,
) -> Vec<RefDecl> {
    let from = join_path(prefix, MODULE_SCOPE);
    let mut modules = Vec::new();
    let mut cursor = root.walk();
    for statement in root.children(&mut cursor) {
        match statement.kind() {
            "import_from_statement" => {
                if let Some(module) = statement
                    .child_by_field_name("module_name")
                    .and_then(|m| python_module_path(m, source, importer))
                {
                    modules.push(module);
                }
            }
            "import_statement" => {
                let mut inner = statement.walk();
                for child in statement.children(&mut inner) {
                    let name = match child.kind() {
                        "dotted_name" => Some(child),
                        "aliased_import" => child.child_by_field_name("name"),
                        _ => None,
                    };
                    if let Some(module) = name.and_then(|n| python_module_path(n, source, importer))
                    {
                        modules.push(module);
                    }
                }
            }
            _ => {}
        }
    }
    modules
        .into_iter()
        .map(|module| RefDecl {
            from_qualified_path: from.clone(),
            to_name: MODULE_SCOPE.to_string(),
            kind: EdgeKind::Imports,
            to_target: RefTarget::Module(module),
        })
        .collect()
}
