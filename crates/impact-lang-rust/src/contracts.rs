//! The routes, events and tables a file has to do with.

use std::collections::HashSet;

use impact_core::{ContractKind, ContractRef, ContractRole, DetectorConfig};
use tree_sitter::Node;

use crate::methods::{impl_type_name, Methods};
use crate::references::last_identifier_text;
use crate::{field_text, join_path};

pub(crate) const HTTP_VERBS: &[&str] =
    &["get", "post", "put", "delete", "patch", "head", "options"];

/// Strips the surrounding quotes from a Rust string literal's raw source text. Doesn't
/// handle escape sequences — route paths and SQL in practice don't need them.
pub(crate) fn string_literal_text(node: Node, source: &[u8]) -> Option<String> {
    if node.kind() != "string_literal" {
        return None;
    }
    let text = node.utf8_text(source).ok()?;
    Some(text.trim_matches('"').to_string())
}

pub(crate) fn first_string_literal(node: Node, source: &[u8]) -> Option<String> {
    if let Some(text) = string_literal_text(node, source) {
        return Some(text);
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if let Some(text) = first_string_literal(child, source) {
            return Some(text);
        }
    }
    None
}

/// A `.route(path, verb(handler))` axum registration call, if `call` is one: the HTTP
/// verb (uppercased) and path from the first two arguments, plus the handler's bare name
/// from the verb call's own argument.
pub(crate) fn axum_route_call(call: Node, source: &[u8]) -> Option<(String, String, String)> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "field_expression" {
        return None;
    }
    let field = field_text(function, "field", source)?;
    if field != "route" {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let path_arg = arguments.named_child(0)?;
    let path = string_literal_text(path_arg, source)?;

    let verb_call = arguments.named_child(1)?;
    if verb_call.kind() != "call_expression" {
        return None;
    }
    // `post(..)` or the same verb through its path, `axum::routing::post(..)`.
    let verb_fn = verb_call.child_by_field_name("function")?;
    let verb = last_identifier_text(verb_fn, source)?.to_lowercase();
    if !HTTP_VERBS.contains(&verb.as_str()) {
        return None;
    }
    let verb_args = verb_call.child_by_field_name("arguments")?;
    let handler_arg = verb_args.named_child(0)?;
    let handler = last_identifier_text(handler_arg, source)?.to_string();

    Some((verb.to_uppercase(), path, handler))
}

pub(crate) fn extract_table_refs(sql: &str) -> Vec<(String, ContractRole)> {
    let tokens: Vec<&str> = sql
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
        .collect();
    let mut out = Vec::new();
    for i in 0..tokens.len() {
        let role = match tokens[i].to_uppercase().as_str() {
            "FROM" | "JOIN" => Some(ContractRole::Reads),
            "INTO" | "UPDATE" => Some(ContractRole::Writes),
            _ => None,
        };
        if let Some(role) = role {
            if let Some(table) = tokens.get(i + 1) {
                out.push((table.to_string(), role));
            }
        }
    }
    out
}

/// What `collect_contracts` reads besides the tree: the detector settings, and the
/// qualified path of every free function this file declares (see `collect_free_fns`).
pub(crate) struct ContractScope<'a> {
    pub(crate) config: &'a DetectorConfig,
    pub(crate) free_fns: &'a HashSet<String>,
    pub(crate) methods: &'a Methods<'a>,
}

/// Records the qualified path of every free function in the file — module-level, inside
/// any inline `mod`, but not an `impl` method or a function nested in another's body.
/// A route's handler named by a bare identifier is one of these when the router sits
/// beside it, and naming it by that path keeps the route off every same-named method
/// elsewhere (`post(search)` vs. a dozen `Store::search`s).
pub(crate) fn collect_free_fns(node: Node, source: &[u8], prefix: &str, out: &mut HashSet<String>) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_item" => {
                if let Some(name) = field_text(child, "name", source) {
                    out.insert(join_path(prefix, name));
                }
            }
            "mod_item" => {
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    collect_free_fns(body, source, &join_path(prefix, name), out);
                }
            }
            _ => {}
        }
    }
}

/// Walks the same item shapes as `collect_refs`, looking for contract relationships:
/// axum route registrations (API), event struct construction and typed parameters
/// (EVENTS), and `sqlx` query macros (DATABASE). Each candidate is emitted regardless of
/// whether it turns out to be real — e.g. every typed function parameter is offered as a
/// possible event consumer — and the linker's exact-match-only contract resolution is
/// what actually filters out the ones that aren't, so this adapter doesn't need to know
/// in advance which type names are events.
pub(crate) fn collect_contracts(
    node: Node,
    source: &[u8],
    prefix: &str,
    current_fn: Option<&str>,
    scope: &ContractScope,
    out: &mut Vec<ContractRef>,
) {
    let config = scope.config;
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_item" => {
                if let Some(name) = field_text(child, "name", source) {
                    let qualified = scope.methods.path_of(child, prefix, name);
                    if let Some(params) = child.child_by_field_name("parameters") {
                        collect_param_events(params, source, &qualified, out);
                    }
                    if let Some(body) = child.child_by_field_name("body") {
                        collect_contracts(body, source, prefix, Some(&qualified), scope, out);
                    }
                }
            }
            "call_expression" => {
                if config.api_frameworks.iter().any(|f| f == "axum") {
                    if let Some((verb, path, handler)) = axum_route_call(child, source) {
                        let local = join_path(prefix, &handler);
                        out.push(ContractRef {
                            contract_kind: ContractKind::ApiRoute,
                            contract_id: format!("{verb} {path}"),
                            symbol_name: if scope.free_fns.contains(&local) {
                                local
                            } else {
                                handler
                            },
                            role: ContractRole::Produces,
                        });
                    }
                }
                // The callee holds the rest of a method chain: in
                // `Router::new().route(a).route(b).with_state(s)` every `.route` but the
                // outermost call sits inside the next call's `function` field.
                if let Some(function) = child.child_by_field_name("function") {
                    collect_contracts(function, source, prefix, current_fn, scope, out);
                }
                if let Some(args) = child.child_by_field_name("arguments") {
                    collect_contracts(args, source, prefix, current_fn, scope, out);
                }
            }
            "struct_expression" => {
                if let Some(from) = current_fn {
                    if let Some(name_node) = child.child_by_field_name("name") {
                        if let Some(name) = last_identifier_text(name_node, source) {
                            out.push(ContractRef {
                                contract_kind: ContractKind::Event,
                                contract_id: name.to_string(),
                                symbol_name: from.to_string(),
                                role: ContractRole::Produces,
                            });
                        }
                    }
                }
            }
            "macro_invocation" => {
                if let (Some(from), Some(macro_path)) =
                    (current_fn, field_text(child, "macro", source))
                {
                    let macro_name = macro_path.rsplit("::").next().unwrap_or(macro_path);
                    if config.database_macros.iter().any(|m| m == macro_name) {
                        if let Some(sql) = first_string_literal(child, source) {
                            for (table, role) in extract_table_refs(&sql) {
                                out.push(ContractRef {
                                    contract_kind: ContractKind::Table,
                                    contract_id: table,
                                    symbol_name: from.to_string(),
                                    role,
                                });
                            }
                        }
                    }
                }
            }
            "impl_item" => {
                if let (Some(type_name), Some(body)) = (
                    impl_type_name(child, source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, type_name);
                    collect_contracts(body, source, &new_prefix, current_fn, scope, out);
                }
            }
            "mod_item" => {
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, name);
                    collect_contracts(body, source, &new_prefix, current_fn, scope, out);
                }
            }
            _ => {
                collect_contracts(child, source, prefix, current_fn, scope, out);
            }
        }
    }
}

/// Offers every typed parameter of a function as a possible event consumer — see
/// `collect_contracts`' doc comment for why over-offering is safe.
pub(crate) fn collect_param_events(
    parameters: Node,
    source: &[u8],
    qualified_fn: &str,
    out: &mut Vec<ContractRef>,
) {
    let mut cursor = parameters.walk();
    for param in parameters.named_children(&mut cursor) {
        if param.kind() != "parameter" {
            continue;
        }
        let Some(type_node) = param.child_by_field_name("type") else {
            continue;
        };
        let Some(name) = last_identifier_text(type_node, source) else {
            continue;
        };
        out.push(ContractRef {
            contract_kind: ContractKind::Event,
            contract_id: name.to_string(),
            symbol_name: qualified_fn.to_string(),
            role: ContractRole::Consumes,
        });
    }
}
