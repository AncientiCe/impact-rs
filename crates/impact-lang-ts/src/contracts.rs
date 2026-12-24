//! The API routes that a file registers.

use impact_core::{ContractKind, ContractRef, ContractRole, DetectorConfig};
use tree_sitter::Node;

use crate::symbols::last_identifier_text;
use crate::{field_text, ts_string_text};

pub(crate) const HTTP_VERBS: &[&str] =
    &["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];

/// An `app.get(path, handler)`-style Express/Fastify route registration, if `call` is
/// one — see the module doc for why both frameworks share this detector. `handler` is
/// only recognized as a plain identifier or `object.method` reference; an inline
/// function/arrow-function handler yields `None` rather than guessing at a name.
pub(crate) fn express_route_call(call: Node, source: &[u8]) -> Option<(String, String, String)> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "member_expression" {
        return None;
    }
    let verb = field_text(function, "property", source)?.to_uppercase();
    if !HTTP_VERBS.contains(&verb.as_str()) {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let path_arg = arguments.named_child(0)?;
    let path = ts_string_text(path_arg, source)?;

    let handler_arg = arguments.named_child(1)?;
    if !matches!(handler_arg.kind(), "identifier" | "member_expression") {
        return None;
    }
    let handler = last_identifier_text(handler_arg, source)?.to_string();

    Some((verb, path, handler))
}

/// Walks the whole file looking for Express/Fastify route registrations. Unlike
/// `collect_refs`, this doesn't need to track an enclosing function or prefix: a route's
/// `symbol_name` is the handler being registered, not whichever function happens to make
/// the registration call, so a plain recursive walk is enough — matching
/// `impact-lang-go`'s `net/http` detector, which has the same shape of independence.
pub(crate) fn collect_contracts(
    node: Node,
    source: &[u8],
    config: &DetectorConfig,
    out: &mut Vec<ContractRef>,
) {
    if node.kind() == "call_expression"
        && config
            .api_frameworks
            .iter()
            .any(|f| f == "express" || f == "fastify")
    {
        if let Some((verb, path, handler)) = express_route_call(node, source) {
            out.push(ContractRef {
                contract_kind: ContractKind::ApiRoute,
                contract_id: format!("{verb} {path}"),
                symbol_name: handler,
                role: ContractRole::Produces,
            });
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_contracts(child, source, config, out);
    }
}
