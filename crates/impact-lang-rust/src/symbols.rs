//! What a file declares.

use impact_core::{ContractKind, DetectorConfig, EventStrategy, MethodShape, NodeKind, SymbolDecl};
use tree_sitter::Node;

use crate::methods::{impl_type_name, Method, Methods};
use crate::references::last_identifier_text;
use crate::{field_text, join_path};

pub(crate) fn push_method(out: &mut Vec<SymbolDecl>, method: &Method, path: &str, is_test: bool) {
    out.push(SymbolDecl {
        kind: NodeKind::Function,
        qualified_path: path.to_string(),
        line: method.node.start_position().row + 1,
        end_line: method.end_line,
        is_test,
        is_generated: false,
        is_default_export: false,
        is_abstract: false,
        method: Some(MethodShape {
            signature: method.parameter.clone(),
            ..MethodShape::default()
        }),
    });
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

/// Contract identity strings are bare, project-wide-unique names (`"PaymentCreated"`,
/// `"payments"`, `"POST /payments"`) — never module-prefixed, unlike regular symbols —
/// so a consuming file elsewhere can reference the same contract by writing the same
/// bare name without needing to know which module declared it.
pub(crate) fn push_contract(out: &mut Vec<SymbolDecl>, kind: ContractKind, name: &str, node: Node) {
    out.push(SymbolDecl {
        kind: NodeKind::Contract(kind),
        qualified_path: name.to_string(),
        line: node.start_position().row + 1,
        end_line: node.end_position().row + 1,
        is_test: false,
        is_generated: false,
        is_default_export: false,
        is_abstract: false,
        method: None,
    });
}

/// Indexes each of an enum's variants as its own `Field`-kind symbol, qualified
/// `<enum_prefix>::<VariantName>` — so a match arm's `Enum::Variant` pattern (see
/// `emit_variant_refs`) has a real node to resolve against via `Resolver`'s "last two
/// segments" tier, which is what lets `--change "remove variant Enum::Variant"` compute
/// a real blast radius instead of only working at whole-enum granularity.
pub(crate) fn push_enum_variants(
    out: &mut Vec<SymbolDecl>,
    enum_prefix: &str,
    enum_item: Node,
    source: &[u8],
) {
    let mut cursor = enum_item.walk();
    for child in enum_item.children(&mut cursor) {
        if child.kind() != "enum_variant_list" {
            continue;
        }
        let mut variant_cursor = child.walk();
        for variant in child.children(&mut variant_cursor) {
            if variant.kind() != "enum_variant" {
                continue;
            }
            let mut name_cursor = variant.walk();
            let name_node = variant
                .children(&mut name_cursor)
                .find(|n| n.kind() == "identifier");
            if let Some(name_node) = name_node {
                if let Ok(name) = name_node.utf8_text(source) {
                    push(out, NodeKind::Field, enum_prefix, name, variant, false);
                }
            }
        }
    }
}

/// Indexes the fields a struct gives names.
fn push_fields(out: &mut Vec<SymbolDecl>, prefix: &str, item: Node, source: &[u8]) {
    let Some(body) = item.child_by_field_name("body") else {
        return;
    };
    let mut cursor = body.walk();
    for field in body.children(&mut cursor) {
        if field.kind() == "field_declaration" {
            if let Some(name) = field_text(field, "name", source) {
                push(out, NodeKind::Value, prefix, name, field, false);
            }
        }
    }
}

pub(crate) fn has_test_attribute(function_item: Node, source: &[u8]) -> bool {
    let mut sibling = function_item.prev_sibling();
    while let Some(node) = sibling {
        match node.kind() {
            "attribute_item" => {
                if is_test_attribute(node, source) {
                    return true;
                }
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        sibling = node.prev_sibling();
    }
    false
}

pub(crate) fn is_test_attribute(attribute_item: Node, source: &[u8]) -> bool {
    let mut cursor = attribute_item.walk();
    for child in attribute_item.children(&mut cursor) {
        // The `attribute` node's inner path (`test`, `tokio::test`) isn't exposed as a
        // named field in this grammar — its own text IS the path, with no `#[...]`
        // wrapper or arguments to strip for the bare attributes this checks for.
        if child.kind() == "attribute" {
            if let Ok(path) = child.utf8_text(source) {
                return matches!(path, "test" | "tokio::test" | "async_std::test");
            }
        }
    }
    false
}

/// Walks top-level items and `impl`/inline-`mod` bodies, extracting one `SymbolDecl` per
/// function, struct, enum, and trait — plus, when config says so, an additional bare-
/// named `Contract` declaration for a type that's an event (per `event_strategy`). Does
/// not descend into function/struct/enum bodies — nested items inside a function are out
/// of scope for this phase.
pub(crate) fn walk(
    node: Node,
    source: &[u8],
    prefix: &str,
    config: &DetectorConfig,
    methods: &Methods,
    out: &mut Vec<SymbolDecl>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_item" => {
                if let Some(name) = field_text(child, "name", source) {
                    let is_test = has_test_attribute(child, source);
                    match methods.at(child) {
                        Some(method) => push_method(out, method, methods.path(method), is_test),
                        None => push(out, NodeKind::Function, prefix, name, child, is_test),
                    }
                }
            }
            "struct_item" => {
                if let Some(name) = field_text(child, "name", source) {
                    push(out, NodeKind::Type, prefix, name, child, false);
                    push_fields(out, &join_path(prefix, name), child, source);
                    if config.event_strategy == EventStrategy::NamingConvention
                        && name.ends_with(config.event_naming_suffix.as_str())
                    {
                        push_contract(out, ContractKind::Event, name, child);
                    }
                }
            }
            "enum_item" => {
                if let Some(name) = field_text(child, "name", source) {
                    push(out, NodeKind::Type, prefix, name, child, false);
                    if config.event_strategy == EventStrategy::NamingConvention
                        && name.ends_with(config.event_naming_suffix.as_str())
                    {
                        push_contract(out, ContractKind::Event, name, child);
                    }
                    let enum_prefix = join_path(prefix, name);
                    push_enum_variants(out, &enum_prefix, child, source);
                }
            }
            "trait_item" => {
                if let Some(name) = field_text(child, "name", source) {
                    push(out, NodeKind::Trait, prefix, name, child, false);
                    // Those of its functions that have a body: a type can do without its own.
                    if let Some(body) = child.child_by_field_name("body") {
                        let new_prefix = join_path(prefix, name);
                        walk(body, source, &new_prefix, config, methods, out);
                    }
                }
            }
            "impl_item" => {
                if config.event_strategy == EventStrategy::MarkerTrait {
                    if let Some(trait_node) = child.child_by_field_name("trait") {
                        if let Some(trait_name) = last_identifier_text(trait_node, source) {
                            if trait_name == config.event_marker_trait {
                                if let Some(type_name) = impl_type_name(child, source) {
                                    push_contract(out, ContractKind::Event, type_name, child);
                                }
                            }
                        }
                    }
                }
                if let (Some(type_name), Some(body)) = (
                    impl_type_name(child, source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, type_name);
                    walk(body, source, &new_prefix, config, methods, out);
                }
            }
            "mod_item" => {
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, name);
                    walk(body, source, &new_prefix, config, methods, out);
                }
            }
            _ => {}
        }
    }
}
