//! What a file declares.

use std::collections::HashMap;

use impact_core::{NodeKind, SymbolDecl};
use tree_sitter::Node;

use crate::facts::{enum_members, is_property};
use crate::scopes::{parameters, property_name};
use crate::written::{is_shared, object_types};
use crate::{field_text, is_function_value, join_path, ts_string_text, unwrap_type_assertion};

/// Whether an `interface_body` member is a callable worth indexing as a symbol: a
/// shorthand `method_signature` (`greet(x): T`) always is; a `property_signature` only is
/// when its own type annotation is itself a `function_type` (`farewell: (x) => T`) — a
/// plain data property (`name: string`) has no call-target to index and stays a non-event.
pub(crate) fn is_callable_interface_member(member: Node) -> bool {
    match member.kind() {
        "method_signature" => true,
        "property_signature" => member
            .child_by_field_name("type")
            .and_then(|annotation| annotation.named_child(0))
            .is_some_and(|inner| inner.kind() == "function_type"),
        _ => false,
    }
}

/// Finds this file's `export default ...` (there's at most one per module, by JS/TS's own
/// rules) and, if it names an identifier this file already declared as a symbol
/// (`export default XScreen` where `const XScreen = ...` or `function XScreen() {}` was
/// collected above), flags that one `SymbolDecl` with `is_default_export`. `export
/// default` is only valid at a file's top level, never nested, so this only needs to scan
/// `root`'s direct children rather than recursing — unlike `walk`, which already handles
/// an exported *declaration* (`export default function Foo() {}`, `export default class
/// Foo {}`) as an ordinary top-level declaration via its ordinary fallthrough, so by the
/// time this runs, the matching `SymbolDecl` already exists in `out` either way; this
/// pass only needs to find *which* one to flag. A higher-order-component wrapper
/// (`export default memo(List)`) flags the component it wraps. An anonymous default export
/// (`export default () => {}`, `export default someCall()`) introduces no name at all —
/// nothing to flag, same as it's never been a symbol of its own.
pub(crate) fn mark_default_export(root: Node, source: &[u8], prefix: &str, out: &mut [SymbolDecl]) {
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        if child.kind() != "export_statement" {
            continue;
        }
        let Some(target) = default_export_target(child, source, prefix) else {
            continue;
        };
        if let Some(symbol) = out.iter_mut().find(|s| s.qualified_path == target) {
            symbol.is_default_export = true;
        }
        return;
    }
}

/// The qualified name an anonymous default export gets: `export default` cannot be
/// followed by a name this file could also declare, so it can never collide with one.
pub(crate) const DEFAULT_EXPORT: &str = "default";

/// The function an `export default` statement exports when it has no name:
/// `export default (options) => async (dispatch) => { ... }`, `export default function () {}`.
pub(crate) fn anonymous_default_function(export_stmt: Node) -> Option<Node> {
    let mut cursor = export_stmt.walk();
    let is_default = export_stmt
        .children(&mut cursor)
        .any(|c| c.kind() == "default");
    if !is_default {
        return None;
    }
    let value = export_stmt.named_child(0)?;
    let is_function = match value.kind() {
        "arrow_function" | "function_expression" | "function" | "generator_function" => true,
        "function_declaration" | "generator_function_declaration" => {
            value.child_by_field_name("name").is_none()
        }
        _ => false,
    };
    is_function.then_some(value)
}

/// Registers a default-exported function with no name as a symbol of its own, `default`,
/// and flags it as the module's default export.
///
/// Without a symbol the calls inside it were attributed to the file's module scope, which
/// every file loading the module runs, so one call there made the whole chain of importers
/// a dependent. With one, the calls belong to the function, and a default import of the
/// module resolves to it.
pub(crate) fn push_anonymous_default_export(
    root: Node,
    prefix: &str,
    is_test_file: bool,
    out: &mut Vec<SymbolDecl>,
) {
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        if child.kind() != "export_statement" {
            continue;
        }
        if let Some(function) = anonymous_default_function(child) {
            push(
                out,
                NodeKind::Function,
                prefix,
                DEFAULT_EXPORT,
                function,
                is_test_file,
            );
            if let Some(symbol) = out.last_mut() {
                symbol.is_default_export = true;
            }
            return;
        }
    }
}

/// The qualified path `export default ...` in `export_statement` names, if it names
/// anything a symbol could exist under: a bare identifier (`export default XScreen`), or
/// a named `function`/`class` declaration (`export default function XScreen() {}`) —
/// `export`/`default` are anonymous keyword tokens (confirmed via a real parse-tree
/// dump), so the exported value is always the statement's one named child. A value
/// wrapped in a higher-order component (`export default memo(List)`,
/// `export default withTheme('card', styles)(Card)`) names the component it wraps.
pub(crate) fn default_export_target(
    export_stmt: Node,
    source: &[u8],
    prefix: &str,
) -> Option<String> {
    let mut cursor = export_stmt.walk();
    let is_default = export_stmt
        .children(&mut cursor)
        .any(|c| c.kind() == "default");
    if !is_default {
        return None;
    }
    let value = export_stmt.named_child(0)?;
    let name = match value.kind() {
        "identifier" | "call_expression" => wrapped_identifier(value, source)?,
        "function_declaration" | "generator_function_declaration" | "class_declaration" => {
            field_text(value, "name", source)?
        }
        _ => return None,
    };
    Some(join_path(prefix, name))
}

/// The identifier a default-exported value wraps: the value itself when it is a bare
/// identifier, or, for a call, the first argument of the outermost call, unwrapped through
/// nested wrappers (`connect(mapState)(withTheme('x', s)(Card))` names `Card`). In a
/// curried HOC (`withTheme('card', styles)(Card)`) the outermost call is the one applied
/// to the component; its configuration lives in the inner call's arguments.
pub(crate) fn wrapped_identifier<'a>(value: Node, source: &'a [u8]) -> Option<&'a str> {
    match value.kind() {
        "identifier" => value.utf8_text(source).ok(),
        "call_expression" => {
            let first_arg = value.child_by_field_name("arguments")?.named_child(0)?;
            wrapped_identifier(first_arg, source)
        }
        _ => None,
    }
}

pub(crate) fn push(
    out: &mut Vec<SymbolDecl>,
    kind: NodeKind,
    prefix: &str,
    name: &str,
    node: Node,
    is_test: bool,
) {
    out.push(SymbolDecl {
        kind,
        qualified_path: join_path(prefix, name),
        line: node.start_position().row + 1,
        end_line: node.end_position().row + 1,
        is_test,
        is_generated: false,
        is_default_export: false,
        is_abstract: false,
        method: None,
    });
}

/// Whether a method is a trap on a `Proxy` handler written inline: a method of an object
/// literal passed straight to `new Proxy(...)`. The runtime invokes a trap when the proxy
/// is used; nothing calls it by name. Indexed as a symbol, its name — `get`, `set`,
/// `apply`, `has` — is one every untyped `map.get()` or `fn.apply()` in the project
/// matches, which made unrelated modules callers of whatever file built the proxy.
pub(crate) fn is_proxy_trap(method: Node, source: &[u8]) -> bool {
    method
        .parent()
        .filter(|handler| handler.kind() == "object")
        .and_then(|handler| handler.parent())
        .filter(|args| args.kind() == "arguments")
        .and_then(|args| args.parent())
        .filter(|construction| construction.kind() == "new_expression")
        .and_then(|construction| construction.child_by_field_name("constructor"))
        .filter(|constructor| constructor.kind() == "identifier")
        .is_some_and(|constructor| constructor.utf8_text(source) == Ok("Proxy"))
}

/// The call names that introduce a named scope in a test file. Jest, Vitest and Mocha all
/// share these, which is the same reasoning `is_test_file` uses: a convention all three
/// agree on is a convention worth reading, unlike the parts where they differ.
///
/// Lifecycle hooks (`beforeEach` and friends) are deliberately absent. They aren't tests
/// and shouldn't be counted as any, and a hook body belongs to whichever block encloses
/// it — which is what happens anyway, since a call's arguments are walked with the
/// enclosing scope unchanged.
pub(crate) const TEST_BLOCK_NAMES: &[&str] =
    &["describe", "context", "suite", "it", "test", "specify"];

/// The scope name a `describe(...)`/`it(...)` call introduces, together with the callback
/// whose body belongs to it — or `None` if this isn't a test block.
///
/// Real suites put every assertion inside an anonymous callback, which introduces no
/// named function and so used to swallow every call in it: a JS/TS project's tests were
/// invisible to this tool entirely. Naming the block after its own title is what makes a
/// reported test something a developer can act on ("run this one") rather than a file
/// reference.
pub(crate) fn test_block<'a>(call: Node<'a>, source: &[u8]) -> Option<(String, Node<'a>)> {
    let callee = call.child_by_field_name("function")?;
    let runner = match callee.kind() {
        "identifier" => callee.utf8_text(source).ok()?,
        // `describe.only(...)`, `it.skip(...)`, `test.concurrent(...)`.
        "member_expression" => callee
            .child_by_field_name("object")
            .filter(|object| object.kind() == "identifier")
            .and_then(|object| object.utf8_text(source).ok())?,
        _ => return None,
    };
    if !TEST_BLOCK_NAMES.contains(&runner) {
        return None;
    }

    let arguments = call.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    let mut title = None;
    let mut body = None;
    for argument in arguments.children(&mut cursor) {
        match argument.kind() {
            "string" if title.is_none() => title = ts_string_text(argument, source),
            "arrow_function" | "function_expression" if body.is_none() => body = Some(argument),
            _ => {}
        }
    }

    // A title that isn't a plain literal (a template string, a variable, a `.each` table)
    // can't be read structurally, so the block falls back to the runner's own name. Two
    // such siblings collapse into one scope, which is a coarser answer than usual but
    // still attributes their calls to the right file and suite.
    let title = title.unwrap_or_else(|| runner.to_string());
    Some((sanitize_block_title(&title), body?))
}

/// Keeps a block title from inventing path segments: `::` is how qualified paths are
/// joined, so a title containing it would parse as nesting that isn't there.
pub(crate) fn sanitize_block_title(title: &str) -> String {
    title.replace("::", ":")
}

/// Walks declarations at any depth (transparently unwrapping `export`/`export default`),
/// extracting one `SymbolDecl` per function, class, method, and interface member —
/// including a named function/arrow/expression declared *inside* another function's body
/// (a local helper closure, e.g. `function outer() { const helper = () => {...} }`).
/// `collect_refs` already recurses into every function body unconditionally and attributes
/// a nested named helper's own calls to a flat `prefix::helper` qualified path (never truly
/// nested through intermediate scopes, regardless of depth) — this walk matches that same
/// scheme, registering each such helper under the *same* `prefix` it was called with rather
/// than a nested one, so the two passes agree on what `helper`'s qualified path is. Without
/// this, `collect_refs` names a caller that `extract_symbols` never created, and the
/// linker's `from`-side lookup fails, silently dropping the whole call — regardless of
/// whether the callee resolves. `class_declaration`/`interface_declaration` bodies are the
/// one case with a genuinely nested prefix (the class/interface name), handled by
/// recursing explicitly with `new_prefix` instead of falling into the generic recursion
/// below. `is_test_file` marks every function/method `is_test` (never a class itself) —
/// see `is_test_file`'s own doc for the convention; a test file's `describe`/`it` blocks
/// are handled entirely by `walk_test_blocks` instead (its own full recursion), so this
/// walk doesn't also descend into them generically once it hands off to that.
pub(crate) fn walk(
    node: Node,
    source: &[u8],
    prefix: &str,
    is_test_file: bool,
    out: &mut Vec<SymbolDecl>,
) {
    let source_text = std::str::from_utf8(source).unwrap_or_default();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_declaration" | "generator_function_declaration" => {
                if let Some(name) = field_text(child, "name", source) {
                    push(out, NodeKind::Function, prefix, name, child, is_test_file);
                }
            }
            "class_declaration" | "abstract_class_declaration" => {
                if let Some(name) = field_text(child, "name", source) {
                    push(out, NodeKind::Type, prefix, name, child, false);
                    if let Some(body) = child.child_by_field_name("body") {
                        let new_prefix = join_path(prefix, name);
                        walk(body, source, &new_prefix, is_test_file, out);
                    }
                }
                continue;
            }
            "method_definition" if !is_proxy_trap(child, source) => {
                let kind = match accessor(child) {
                    // Read like an attribute, never called.
                    Some("get") => NodeKind::Field,
                    // The getter already stands for the property.
                    Some(_) if has_getter(child, source) => {
                        walk(child, source, prefix, is_test_file, out);
                        continue;
                    }
                    Some(_) => NodeKind::Field,
                    None => NodeKind::Function,
                };
                if let Some(name) = field_text(child, "name", source) {
                    push(out, kind, prefix, name, child, is_test_file);
                    if name == "constructor" {
                        for parameter in parameters(child).into_iter().filter(|p| is_property(*p)) {
                            let name = parameter.child_by_field_name("pattern");
                            push_field(name, parameter, source, prefix, out);
                        }
                    }
                }
            }
            // `handle = () => {..}`: a method in all but syntax.
            "public_field_definition" | "field_definition" => {
                if let Some(name) = function_field_name(child, source) {
                    push(out, NodeKind::Function, prefix, name, child, is_test_file);
                } else {
                    let name = child.child_by_field_name("name");
                    push_field(name, child, source, prefix, out);
                }
            }
            "enum_declaration" => {
                let name = field_text(child, "name", source);
                let name = name.filter(|_| !is_shared(child, source_text));
                if let (Some(name), Some(body)) = (name, child.child_by_field_name("body")) {
                    push(out, NodeKind::Type, prefix, name, child, false);
                    let prefix = join_path(prefix, name);
                    for member in enum_members(body) {
                        push_field(Some(member), member, source, &prefix, out);
                    }
                }
                continue;
            }
            "type_alias_declaration" => {
                let name = field_text(child, "name", source);
                if let (Some(name), Some(objects)) = (name, object_types(child, source_text)) {
                    push(out, NodeKind::Type, prefix, name, child, false);
                    let prefix = join_path(prefix, name);
                    for object in objects {
                        push_fields(object, source, &prefix, out);
                    }
                }
                continue;
            }
            "interface_declaration" => {
                if let Some(name) = field_text(child, "name", source) {
                    push(out, NodeKind::Type, prefix, name, child, false);
                    if let Some(body) = child.child_by_field_name("body") {
                        let new_prefix = join_path(prefix, name);
                        push_fields(body, source, &new_prefix, out);
                        let mut inner = body.walk();
                        for member in body.children(&mut inner) {
                            if is_callable_interface_member(member) {
                                if let Some(method_name) = field_text(member, "name", source) {
                                    push(
                                        out,
                                        NodeKind::Function,
                                        &new_prefix,
                                        method_name,
                                        member,
                                        false,
                                    );
                                }
                            }
                        }
                    }
                }
                continue;
            }
            "lexical_declaration" | "variable_declaration" => {
                push_fn_valued_declarators(child, source, prefix, is_test_file, out);
                push_call_valued_declarators(child, source, prefix, is_test_file, out);
            }
            "expression_statement" => {
                if let Some((name, function)) = exports_assigned_function(child, source) {
                    push(
                        out,
                        NodeKind::Function,
                        prefix,
                        name,
                        function,
                        is_test_file,
                    );
                }
            }
            _ if is_test_file => {
                walk_test_blocks(child, source, prefix, out);
                continue;
            }
            _ => {}
        }
        // Keep descending with the same `prefix` regardless of what (if anything) this
        // child was — this is what reaches a named helper nested inside a function body,
        // an `if`/`try` block, or any other depth, instead of stopping after one level.
        // `export_statement` (`export function foo() {}`) needs no special unwrap arm any
        // more: it isn't matched above, so it falls straight through to this same
        // recursion, same as it would if we'd special-cased it.
        walk(child, source, prefix, is_test_file, out);
    }
}

/// Registers a plain field, which only something known to be of its type leads to.
pub(crate) fn push_field(
    name: Option<Node>,
    field: Node,
    source: &[u8],
    prefix: &str,
    out: &mut Vec<SymbolDecl>,
) {
    let source = std::str::from_utf8(source).unwrap_or_default();
    if let Some(name) = name.and_then(|n| property_name(n, source)) {
        push(out, NodeKind::Value, prefix, name, field, false);
    }
}

/// The members of an interface or an object type that aren't functions already.
pub(crate) fn push_fields(body: Node, source: &[u8], prefix: &str, out: &mut Vec<SymbolDecl>) {
    let mut cursor = body.walk();
    for member in body.named_children(&mut cursor) {
        let is_plain = match body.kind() {
            "object_type" => matches!(member.kind(), "property_signature" | "method_signature"),
            _ => member.kind() == "property_signature" && !is_callable_interface_member(member),
        };
        if is_plain {
            let name = member.child_by_field_name("name");
            push_field(name, member, source, prefix, out);
        }
    }
}

/// `get` or `set` for an accessor method.
pub(crate) fn accessor(method: Node) -> Option<&'static str> {
    let mut cursor = method.walk();
    let found = method.children(&mut cursor).find_map(|c| match c.kind() {
        "get" => Some("get"),
        "set" => Some("set"),
        _ => None,
    });
    found
}

/// Whether the class body around a setter also has a getter of its name.
pub(crate) fn has_getter(setter: Node, source: &[u8]) -> bool {
    let name = field_text(setter, "name", source);
    let Some(body) = setter.parent() else {
        return false;
    };
    let mut cursor = body.walk();
    let found = body
        .named_children(&mut cursor)
        .any(|m| accessor(m) == Some("get") && field_text(m, "name", source) == name);
    found
}

/// The name of a class field that holds a function.
pub(crate) fn function_field_name<'a>(field: Node, source: &'a [u8]) -> Option<&'a str> {
    field
        .child_by_field_name("value")
        .filter(|v| is_function_value(*v))?;
    // The JavaScript side of the grammar calls the same child `property`.
    field_text(field, "name", source).or_else(|| field_text(field, "property", source))
}

/// Finds `describe`/`it` blocks at any depth in a test file and registers each as a
/// symbol named after its own title, nested under whichever blocks enclose it.
///
/// Separate from `walk` because it wants the opposite thing: `walk` deliberately stops at
/// a function body, while a suite's structure *is* nested function bodies, and the tests
/// worth naming are all inside them.
pub(crate) fn walk_test_blocks(node: Node, source: &[u8], prefix: &str, out: &mut Vec<SymbolDecl>) {
    if node.kind() == "call_expression" {
        if let Some((title, body)) = test_block(node, source) {
            push(out, NodeKind::Function, prefix, &title, node, true);
            let new_prefix = join_path(prefix, &title);
            walk_test_blocks(body, source, &new_prefix, out);
            return;
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_test_blocks(child, source, prefix, out);
    }
}

/// `exports.name = function () {}` / `module.exports.name = () => ...` — how a CommonJS
/// module names a function it exports, which is a statement rather than a declaration.
/// Returns the exported name (the property, which is what importers write, not the function
/// expression's own optional name) and the function node.
///
/// Only a top-level statement qualifies, and only when the target is `exports.<name>` or
/// `module.exports.<name>` — any other assignment (`this.handler = ...`, `obj.x = ...`) has
/// an owner this adapter can't name.
pub(crate) fn exports_assigned_function<'a>(
    statement: Node<'a>,
    source: &'a [u8],
) -> Option<(&'a str, Node<'a>)> {
    let assignment = statement
        .named_child(0)
        .filter(|n| n.kind() == "assignment_expression")?;
    let function = assignment.child_by_field_name("right").filter(|v| {
        matches!(
            v.kind(),
            "arrow_function" | "function_expression" | "generator_function"
        )
    })?;
    let target = assignment
        .child_by_field_name("left")
        .filter(|l| l.kind() == "member_expression")?;
    let owner = target
        .child_by_field_name("object")?
        .utf8_text(source)
        .ok()?;
    if owner != "exports" && owner != "module.exports" {
        return None;
    }
    let name = target
        .child_by_field_name("property")?
        .utf8_text(source)
        .ok()?;
    Some((name, function))
}

/// A `const`/`let`/`var` declaration's `variable_declarator` children whose value is an
/// `arrow_function` or `function_expression` are named function-scopes too —
/// `const Foo = () => {...}` and `const Foo = function () {...}` are the dominant style
/// for React/React Native components and hooks, and were previously invisible to this
/// adapter entirely (see the module doc for the false-negative this fixes). Anything else
/// (`const x = 5`, `const { a, b } = y`) isn't a function and is skipped.
pub(crate) fn push_fn_valued_declarators(
    decl: Node,
    source: &[u8],
    prefix: &str,
    is_test_file: bool,
    out: &mut Vec<SymbolDecl>,
) {
    let mut cursor = decl.walk();
    for declarator in decl.children(&mut cursor) {
        if declarator.kind() != "variable_declarator" {
            continue;
        }
        let is_fn_value = declarator.child_by_field_name("value").is_some_and(|v| {
            matches!(
                v.kind(),
                "arrow_function" | "function_expression" | "generator_function"
            )
        });
        if !is_fn_value {
            continue;
        }
        if let Some(name) = field_text(declarator, "name", source) {
            push(
                out,
                NodeKind::Function,
                prefix,
                name,
                declarator,
                is_test_file,
            );
        }
    }
}

/// A top-level `const`/`let`/`var` whose initializer *calls* something runs that call at
/// module load, which makes the binding a call site with a name — the only name there is
/// to attribute the call to, since no function encloses it. Registering it as a symbol is
/// what keeps `export const CLIENT = createClient(config)` from vanishing out of
/// `config`'s blast radius.
///
/// A binding whose initializer calls nothing (`const COLORS = ['red']`) isn't a call site
/// and isn't indexed — this is about not losing edges, not about cataloguing constants.
/// Function-valued declarators are already handled by `push_fn_valued_declarators`.
pub(crate) fn push_call_valued_declarators(
    decl: Node,
    source: &[u8],
    prefix: &str,
    is_test_file: bool,
    out: &mut Vec<SymbolDecl>,
) {
    let mut cursor = decl.walk();
    for declarator in decl.children(&mut cursor) {
        if declarator.kind() != "variable_declarator" {
            continue;
        }
        let Some(value) = declarator.child_by_field_name("value") else {
            continue;
        };
        if matches!(
            value.kind(),
            "arrow_function" | "function_expression" | "generator_function"
        ) {
            continue;
        }
        if !contains_call(value) {
            continue;
        }
        if let Some(name) = field_text(declarator, "name", source) {
            push(out, NodeKind::Field, prefix, name, declarator, is_test_file);
        }
    }
}

/// A module-level `const`/`let`/`var` bound to an object literal — a shared options object
/// (`export default defaultOptions`, `const routes = { ... } as const`) that other files
/// import and hand around as data. It runs no call and holds no function, so nothing else
/// indexes it, and an import of it then resolved to nothing: a file passing it as
/// `screenOptions={defaultOptions}` was never reported as depending on it.
///
/// Top level only (including through `export`): an object built inside a function is that
/// function's local, not something another file can import.
pub(crate) fn push_object_valued_top_level(
    root: Node,
    source: &[u8],
    prefix: &str,
    is_test_file: bool,
    out: &mut Vec<SymbolDecl>,
) {
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        let decl = if child.kind() == "export_statement" {
            let mut inner = child.walk();
            let found = child
                .children(&mut inner)
                .find(|c| matches!(c.kind(), "lexical_declaration" | "variable_declaration"));
            match found {
                Some(d) => d,
                None => continue,
            }
        } else if matches!(child.kind(), "lexical_declaration" | "variable_declaration") {
            child
        } else {
            continue;
        };
        let mut declarators = decl.walk();
        for declarator in decl.children(&mut declarators) {
            if declarator.kind() != "variable_declarator" {
                continue;
            }
            let is_object = declarator
                .child_by_field_name("value")
                .is_some_and(|v| unwrap_type_assertion(v).kind() == "object");
            if !is_object {
                continue;
            }
            if let Some(name) = field_text(declarator, "name", source) {
                push(out, NodeKind::Field, prefix, name, declarator, is_test_file);
            }
        }
    }
}

/// Stretches an interface's span over a constant of the same name declared after it.
///
/// `interface User {..}` followed by `const User = schema(..)` is one name with a type half
/// and a value half, and one symbol here. Spanning the interface alone, a change to the
/// constant's own body would touch nothing.
pub(crate) fn merge_interface_values(
    root: Node,
    source: &[u8],
    prefix: &str,
    out: &mut [SymbolDecl],
) {
    let mut cursor = root.walk();
    for statement in root.children(&mut cursor) {
        let declaration = match statement.kind() {
            "export_statement" => statement.child_by_field_name("declaration"),
            _ => Some(statement),
        };
        let Some(declaration) = declaration.filter(|d| d.kind() == "lexical_declaration") else {
            continue;
        };
        let mut inner = declaration.walk();
        for declarator in declaration.named_children(&mut inner) {
            let Some(name) = field_text(declarator, "name", source) else {
                continue;
            };
            let path = join_path(prefix, name);
            let end_line = declarator.end_position().row + 1;
            for symbol in out
                .iter_mut()
                .filter(|s| s.kind == NodeKind::Type && s.qualified_path == path)
            {
                symbol.end_line = symbol.end_line.max(end_line);
            }
        }
    }
}

/// Leaves one symbol per path. Two would share every caller's reference, and only one of
/// them could get it.
///
/// A type stays, stretched over its value half (see `merge_interface_values`); otherwise a
/// function stays over a field, which is a local of that name inside it or a getter's.
pub(crate) fn merge_same_named(out: &mut Vec<SymbolDecl>) {
    let rank = |kind: &NodeKind| match kind {
        NodeKind::Type | NodeKind::Trait => 0,
        NodeKind::Function => 1,
        _ => 2,
    };
    let mut kept: HashMap<String, usize> = HashMap::new();
    let mut merged: Vec<SymbolDecl> = Vec::with_capacity(out.len());
    for symbol in out.drain(..) {
        if matches!(symbol.kind, NodeKind::Contract(_)) {
            merged.push(symbol);
            continue;
        }
        let Some(&at) = kept.get(&symbol.qualified_path) else {
            kept.insert(symbol.qualified_path.clone(), merged.len());
            merged.push(symbol);
            continue;
        };
        let first = &mut merged[at];
        if first.kind == symbol.kind {
            merged.push(symbol);
            continue;
        }
        let (line, end_line) = (
            first.line.min(symbol.line),
            first.end_line.max(symbol.end_line),
        );
        if rank(&symbol.kind) < rank(&first.kind) {
            *first = symbol;
        }
        if first.kind == NodeKind::Type {
            first.line = line;
            first.end_line = end_line;
        }
    }
    *out = merged;
}

/// Whether this subtree performs a call — the test for "does this initializer do work?".
pub(crate) fn contains_call(node: Node) -> bool {
    if node.kind() == "call_expression" {
        return true;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if contains_call(child) {
            return true;
        }
    }
    false
}

/// Whether this subtree contains an array literal — the test for "might this initializer
/// be a registry of function values?" (`const sagas = [fooSaga, barSaga]`). Mirrors
/// `contains_call`'s shape and purpose: a top-level binding with no enclosing function is
/// otherwise the only thing a reference found inside it could be attributed to.
pub(crate) fn contains_array(node: Node) -> bool {
    if node.kind() == "array" {
        return true;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if contains_array(child) {
            return true;
        }
    }
    false
}

/// The rightmost identifier-like leaf in a callee expression: `foo` for `foo()`, `method`
/// for `t.method()` (a `member_expression`). Same structural, non-type-aware approach as
/// `impact-lang-rust`'s `last_identifier_text`, for the same reason: it's the name the
/// linker needs to match, not a claim of knowing what `t` resolves to.
pub(crate) fn last_identifier_text<'a>(node: Node, source: &'a [u8]) -> Option<&'a str> {
    if matches!(
        node.kind(),
        "identifier" | "property_identifier" | "type_identifier"
    ) {
        return node.utf8_text(source).ok();
    }
    let mut cursor = node.walk();
    let mut result = None;
    for child in node.children(&mut cursor) {
        if let Some(text) = last_identifier_text(child, source) {
            result = Some(text);
        }
    }
    result
}
