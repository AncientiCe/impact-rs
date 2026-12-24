//! API routes declared by a decorator right above a function (see the crate's doc).

use impact_core::{ContractKind, ContractRef, ContractRole, DetectorConfig};
use tree_sitter::Node;

use crate::{field_text, find_child_of_kind, join_path, python_string_text};

const HTTP_VERBS: &[&str] = &["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];

/// The first positional (non-keyword) argument, if it's a plain string literal — the
/// route path in every recognized decorator shape. Positional arguments always precede
/// keyword ones in Python call syntax, so the first named child that isn't a
/// `keyword_argument` is either the path or, if it's not a `string`, an expression this
/// adapter can't resolve structurally (never guessed at).
fn first_positional_string(arguments: Node, source: &[u8]) -> Option<String> {
    let mut cursor = arguments.walk();
    for child in arguments.named_children(&mut cursor) {
        if child.kind() == "keyword_argument" {
            continue;
        }
        return python_string_text(child, source);
    }
    None
}

/// Flask's `methods=[...]` keyword argument on `@app.route(...)`, if present: the first
/// string in the list. Flask accepts multiple methods per route; this adapter only
/// surfaces the first, matching every other adapter's "one clear case, not exhaustive
/// coverage" scope for a feature that's rare in practice (most routes list one method).
fn flask_methods_keyword(arguments: Node, source: &[u8]) -> Option<String> {
    let mut cursor = arguments.walk();
    let keyword = arguments.named_children(&mut cursor).find(|c| {
        c.kind() == "keyword_argument" && field_text(*c, "name", source) == Some("methods")
    })?;
    let value = keyword.child_by_field_name("value")?;
    if value.kind() != "list" {
        return None;
    }
    let first_string = find_child_of_kind(value, "string")?;
    python_string_text(first_string, source)
}

/// A FastAPI/Flask route decorator, if `decorator` is one: `@app.get(path)`-style verb
/// aliases (both frameworks), or Flask's `@app.route(path, methods=[...])`. Returns the
/// HTTP verb (uppercased) and path.
fn python_route_decorator(
    decorator: Node,
    source: &[u8],
    config: &DetectorConfig,
) -> Option<(String, String)> {
    let call = find_child_of_kind(decorator, "call")?;
    let function = call.child_by_field_name("function")?;
    if function.kind() != "attribute" {
        return None;
    }
    let method_name = field_text(function, "attribute", source)?;
    let arguments = call.child_by_field_name("arguments")?;
    let path = first_positional_string(arguments, source)?;

    if method_name == "route" {
        if !config.api_frameworks.iter().any(|f| f == "flask") {
            return None;
        }
        let verb = flask_methods_keyword(arguments, source).unwrap_or_else(|| "GET".to_string());
        return Some((verb, path));
    }

    let verb = method_name.to_uppercase();
    if !HTTP_VERBS.contains(&verb.as_str()) {
        return None;
    }
    if !config
        .api_frameworks
        .iter()
        .any(|f| f == "fastapi" || f == "flask")
    {
        return None;
    }
    Some((verb, path))
}

/// Walks the same declaration shapes as `walk`, looking for a route decorator directly
/// above a `def` (see the module doc). Doesn't descend into function bodies — a route
/// registration always decorates a top-level or class-body function, matching every
/// other adapter's contract-detection scope.
pub(crate) fn collect_contracts(
    node: Node,
    source: &[u8],
    prefix: &str,
    config: &DetectorConfig,
    out: &mut Vec<ContractRef>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "decorated_definition" => {
                if let Some(func_def) = find_child_of_kind(child, "function_definition") {
                    if let Some(name) = field_text(func_def, "name", source) {
                        let qualified = join_path(prefix, name);
                        let mut dec_cursor = child.walk();
                        for decorator in child
                            .children(&mut dec_cursor)
                            .filter(|c| c.kind() == "decorator")
                        {
                            if let Some((verb, path)) =
                                python_route_decorator(decorator, source, config)
                            {
                                out.push(ContractRef {
                                    contract_kind: ContractKind::ApiRoute,
                                    contract_id: format!("{verb} {path}"),
                                    symbol_name: qualified.clone(),
                                    role: ContractRole::Produces,
                                });
                            }
                        }
                    }
                }
            }
            "class_definition" => {
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, name);
                    collect_contracts(body, source, &new_prefix, config, out);
                }
            }
            _ => {}
        }
    }
}
