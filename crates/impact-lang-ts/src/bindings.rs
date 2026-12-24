//! What parameters, local variables and fields are declared to hold.

use std::collections::HashMap;
use std::ops::Range;

use impact_core::Bindings;
use tree_sitter::Node;

use crate::{field_text, is_class, is_function, is_function_value};

/// Records what each parameter and local variable in this file holds, where the code says
/// so: an annotation (`c: Context`) or a construction (`const c = new Context()`). Any
/// other binding is recorded as unknown, which is still worth knowing: the name is then not
/// the imported or top-level one it hides.
///
/// A top-level name is recorded only when its type is known, and one bound to a function
/// never is: that name is the function's own.
pub(crate) fn collect_bindings(
    node: Node,
    source: &[u8],
    scope: &Range<usize>,
    out: &mut Bindings,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if is_function(child) {
            let inner = child.byte_range();
            if let Some(only) = child.child_by_field_name("parameter") {
                bind_pattern(only, None, source, &inner, out);
            }
            if let Some(parameters) = child.child_by_field_name("parameters") {
                let mut each = parameters.walk();
                for parameter in parameters.named_children(&mut each) {
                    let declared = parameter
                        .child_by_field_name("type")
                        .and_then(|t| annotated_type(t, source));
                    // Plain JavaScript puts the pattern there with no wrapper.
                    let pattern = parameter
                        .child_by_field_name("pattern")
                        .unwrap_or(parameter);
                    bind_pattern(pattern, declared, source, &inner, out);
                }
            }
            collect_bindings(child, source, &inner, out);
            continue;
        }
        if child.kind() == "variable_declarator" {
            let value = child.child_by_field_name("value");
            let declared = child
                .child_by_field_name("type")
                .and_then(|t| annotated_type(t, source))
                .or_else(|| constructed_type(value?, source));
            let is_top_level = child
                .parent()
                .and_then(|declaration| declaration.parent())
                .is_some_and(|p| matches!(p.kind(), "program" | "export_statement"));
            let is_named_function = value.is_some_and(is_function_value);
            if let Some(name) = child
                .child_by_field_name("name")
                .filter(|_| !is_named_function && !(is_top_level && declared.is_none()))
            {
                bind_pattern(name, declared, source, scope, out);
            }
        }
        collect_bindings(child, source, scope, out);
    }
}

/// Binds every name a pattern introduces: `c`, or each of `{ a, b: { c }, ...rest }`.
pub(crate) fn bind_pattern(
    pattern: Node,
    declared: Option<String>,
    source: &[u8],
    scope: &Range<usize>,
    out: &mut Bindings,
) {
    match pattern.kind() {
        "identifier" | "shorthand_property_identifier_pattern" => {
            if let Ok(name) = pattern.utf8_text(source) {
                out.add(name, scope.clone(), pattern.start_byte(), declared);
            }
        }
        "pair_pattern" => {
            if let Some(value) = pattern.child_by_field_name("value") {
                bind_pattern(value, None, source, scope, out);
            }
        }
        "assignment_pattern" | "object_assignment_pattern" => {
            if let Some(left) = pattern.child_by_field_name("left") {
                bind_pattern(left, declared, source, scope, out);
            }
        }
        "object_pattern" | "array_pattern" | "rest_pattern" => {
            let mut cursor = pattern.walk();
            for part in pattern.named_children(&mut cursor) {
                bind_pattern(part, None, source, scope, out);
            }
        }
        _ => {}
    }
}

/// The class or interface a type annotation names: `Context` for `Context`, `Context<E>`
/// and `Context | undefined`, `core::Schema` for `core.Schema`. `None` for a container or
/// anything composed.
pub(crate) fn annotated_type(annotation: Node, source: &[u8]) -> Option<String> {
    match annotation.kind() {
        "type_annotation" => annotated_type(annotation.named_child(0)?, source),
        "type_identifier" => annotation.utf8_text(source).ok().map(str::to_string),
        "nested_type_identifier" => annotation
            .utf8_text(source)
            .ok()
            .map(|text| text.replace('.', "::")),
        "generic_type" => annotated_type(annotation.child_by_field_name("name")?, source),
        "union_type" => {
            let mut cursor = annotation.walk();
            let mut named = annotation
                .named_children(&mut cursor)
                .filter(|t| t.kind() != "literal_type" && t.kind() != "predefined_type");
            let only = named.next()?;
            named
                .next()
                .is_none()
                .then(|| annotated_type(only, source))?
        }
        _ => None,
    }
}

/// The class a value is an instance of, when it is written as `new Context(..)`.
pub(crate) fn constructed_type(value: Node, source: &[u8]) -> Option<String> {
    match value.kind() {
        "new_expression" => dotted_name(value.child_by_field_name("constructor")?, source),
        "as_expression"
        | "satisfies_expression"
        | "parenthesized_expression"
        | "await_expression" => constructed_type(value.named_child(0)?, source),
        _ => None,
    }
}

/// `core.Schema` as `core::Schema`; `None` for anything but plain names and dots.
pub(crate) fn dotted_name(node: Node, source: &[u8]) -> Option<String> {
    match node.kind() {
        "identifier" | "type_identifier" => node.utf8_text(source).ok().map(str::to_string),
        "member_expression" => {
            let object = dotted_name(node.child_by_field_name("object")?, source)?;
            Some(format!(
                "{object}::{}",
                field_text(node, "property", source)?
            ))
        }
        "nested_type_identifier" => node
            .utf8_text(source)
            .ok()
            .map(|text| text.replace('.', "::")),
        _ => None,
    }
}

/// Records the type of each class field this file states: `service: Service`,
/// `service = new Service()`, or a constructor's `private service: Service`.
///
/// Keyed by field name across the file. A name two classes give different types is no
/// evidence, and maps to `None`.
pub(crate) fn collect_field_types(
    node: Node,
    source: &[u8],
    out: &mut HashMap<String, Option<String>>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        let name = match child.kind() {
            "public_field_definition" => field_text(child, "name", source),
            "required_parameter" | "optional_parameter" => {
                let mut inner = child.walk();
                let is_field = child
                    .children(&mut inner)
                    .any(|c| matches!(c.kind(), "accessibility_modifier" | "readonly"));
                field_text(child, "pattern", source).filter(|_| is_field)
            }
            _ => None,
        };
        if let Some(name) = name {
            let declared = child
                .child_by_field_name("type")
                .and_then(|t| annotated_type(t, source))
                .or_else(|| constructed_type(child.child_by_field_name("value")?, source));
            let agrees = out.get(name).is_none_or(|known| *known == declared);
            out.insert(name.to_string(), declared.filter(|_| agrees));
        }
        collect_field_types(child, source, out);
    }
}

/// The class whose body a node stands in.
pub(crate) fn enclosing_class(node: Node) -> Option<Node> {
    let mut at = node.parent();
    while let Some(ancestor) = at {
        if is_class(ancestor) {
            return Some(ancestor);
        }
        at = ancestor.parent();
    }
    None
}
