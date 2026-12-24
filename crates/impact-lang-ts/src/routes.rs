//! Screens that are registered and navigated to by name.

use impact_core::{EdgeKind, NodeKind, RefDecl, RefTarget, SymbolDecl};
use tree_sitter::Node;

use crate::references::FileContext;
use crate::{field_text, join_path};

/// A JSX attribute's `{expr}` value, if `expr` is a bare identifier — `component={Foo}`,
/// not a string (`name="Foo"`), a call, or an inline arrow/function. `jsx_attribute` has
/// no named fields (confirmed via a real parse-tree dump), so the value is its second
/// named child when present at all (a boolean shorthand attribute like `<Foo disabled />`
/// has none).
pub(crate) fn jsx_attribute_value_identifier(attribute: Node) -> Option<Node> {
    let value = attribute.named_child(1)?;
    if value.kind() != "jsx_expression" {
        return None;
    }
    let inner = value.named_child(0)?;
    (inner.kind() == "identifier").then_some(inner)
}

/// The base identifier a JSX tag name resolves through — confirmed via a real parse-tree
/// dump: `jsx_opening_element`/`jsx_self_closing_element` expose it as a `name` field,
/// either a plain `identifier` (`<Screen>`) or a `member_expression` (`<Screen.Scrollable>`,
/// the shape a component exported via `Object.assign(Base, { Variant })` is reached
/// through). For the member-expression form, the imported binding is the left-most
/// `object` (`Screen`), not the `property` being accessed on it — recurses to reach it
/// through arbitrarily nested namespaced tags (`<A.B.C>`).
pub(crate) fn jsx_tag_name_identifier(name: Node) -> Option<Node> {
    match name.kind() {
        "identifier" => Some(name),
        "member_expression" => jsx_tag_name_identifier(name.child_by_field_name("object")?),
        _ => None,
    }
}

/// The `NavigationContainer` methods that move to a screen by the route name it is
/// registered under.
pub(crate) const NAVIGATE_METHODS: &[&str] = &["navigate", "push", "popTo", "replace", "jumpTo"];

/// The prefix of the synthetic symbol standing for a route name (`route:Detail`).
///
/// A screen is registered under a name (`<Stack.Screen name={Screens.Detail}
/// component={DetailScreen} />`) and reached by that name from somewhere else
/// (`navigation.navigate(Screens.Detail)`). Neither file mentions the other, so the only
/// thing the two share is the name. Each registration becomes a symbol `route:<name>` that
/// references its component, and each navigate call references `route:<name>` by name, so
/// the linker joins them the way it joins any other name — and a screen's blast radius
/// reaches the code that navigates to it.
pub(crate) const ROUTE_PREFIX: &str = "route:";

/// A route name written in source: a string (`"Detail"`) or the member of an enum or
/// constants object (`Screens.Detail`, keyed by `Detail`). Enum members are usually named
/// after their value, which is what lets the two forms meet. Anything else — a variable, a
/// template string — has no name to read statically.
pub(crate) fn route_key(node: Node, source: &[u8]) -> Option<String> {
    let name = match node.kind() {
        "jsx_expression" => return route_key(node.named_child(0)?, source),
        "string" => node
            .named_child(0)
            .filter(|fragment| fragment.kind() == "string_fragment")?
            .utf8_text(source)
            .ok()?,
        "member_expression" => field_text(node, "property", source)?,
        "property_identifier" => node.utf8_text(source).ok()?,
        _ => return None,
    };
    (!name.is_empty()).then(|| name.replace("::", ":"))
}

/// A route registration's route name and component, in either form React Navigation takes:
/// a `<Stack.Screen name=... component={Foo} />` element (a screen given as a render
/// callback, `{() => <Foo />}`, names no component to point at), or an entry of the static
/// config's `screens` object — `Detail: { screen: DetailScreen }` or `Detail: DetailScreen`.
pub(crate) fn route_registration<'a>(node: Node<'a>, source: &[u8]) -> Option<(String, Node<'a>)> {
    match node.kind() {
        "jsx_opening_element" | "jsx_self_closing_element" => {
            screen_element_registration(node, source)
        }
        "pair" => static_screen_registration(node, source),
        _ => None,
    }
}

pub(crate) fn screen_element_registration<'a>(
    element: Node<'a>,
    source: &[u8],
) -> Option<(String, Node<'a>)> {
    let tag = element.child_by_field_name("name")?;
    let tag_name = match tag.kind() {
        "identifier" => tag.utf8_text(source).ok()?,
        "member_expression" => field_text(tag, "property", source)?,
        _ => return None,
    };
    if tag_name != "Screen" {
        return None;
    }
    let mut key = None;
    let mut component = None;
    let mut cursor = element.walk();
    for attribute in element.children(&mut cursor) {
        if attribute.kind() != "jsx_attribute" {
            continue;
        }
        let attribute_name = attribute.named_child(0)?.utf8_text(source).ok()?;
        match attribute_name {
            "name" => key = route_key(attribute.named_child(1)?, source),
            "component" => component = jsx_attribute_value_identifier(attribute),
            _ => {}
        }
    }
    Some((key?, component?))
}

/// `Detail: { screen: DetailScreen, options }` or `Detail: DetailScreen`, an entry of a
/// `screens: { ... }` object. Only an entry directly under a property named `screens` is a
/// registration, so a `screen: 'Conversation'` inside navigate params, or any other object
/// with a `screen` key, is not read as one.
pub(crate) fn static_screen_registration<'a>(
    pair: Node<'a>,
    source: &[u8],
) -> Option<(String, Node<'a>)> {
    let screens = pair.parent()?.parent()?;
    if screens.kind() != "pair" || field_text(screens, "key", source)? != "screens" {
        return None;
    }
    let key = route_key(pair.child_by_field_name("key")?, source)?;
    let value = pair.child_by_field_name("value")?;
    let component = match value.kind() {
        "identifier" => value,
        "object" => {
            let mut cursor = value.walk();
            let entry = value.children(&mut cursor).find(|entry| {
                entry.kind() == "pair" && field_text(*entry, "key", source) == Some("screen")
            })?;
            let component = entry.child_by_field_name("value")?;
            (component.kind() == "identifier").then_some(component)?
        }
        _ => return None,
    };
    Some((key, component))
}

/// Registers one `route:<name>` symbol per distinct route name a file's
/// registrations declare, at the first one that declares it.
pub(crate) fn push_route_registrations(
    node: Node,
    source: &[u8],
    prefix: &str,
    out: &mut Vec<SymbolDecl>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if let Some((key, _)) = route_registration(child, source) {
            let qualified = join_path(prefix, &format!("{ROUTE_PREFIX}{key}"));
            if !out.iter().any(|s| s.qualified_path == qualified) {
                out.push(SymbolDecl {
                    kind: NodeKind::Field,
                    qualified_path: qualified,
                    line: child.start_position().row + 1,
                    end_line: child.end_position().row + 1,
                    is_test: false,
                    is_generated: false,
                    is_default_export: false,
                    is_abstract: false,
                    method: None,
                });
            }
        }
        push_route_registrations(child, source, prefix, out);
    }
}

/// The edge from a `route:<name>` registration symbol to the component it registers.
pub(crate) fn collect_route_registration<'t>(
    node: Node<'t>,
    source: &[u8],
    prefix: &str,
    scope: &FileContext<'t>,
    out: &mut Vec<RefDecl>,
) {
    let Some((key, component)) = route_registration(node, source) else {
        return;
    };
    let Ok(name) = component.utf8_text(source) else {
        return;
    };
    let to_target = scope.bare(name);
    if matches!(to_target, RefTarget::Opaque) {
        return;
    }
    out.push(RefDecl {
        from_qualified_path: join_path(prefix, &format!("{ROUTE_PREFIX}{key}")),
        to_name: scope.original_name(name).to_string(),
        kind: EdgeKind::References,
        to_target,
    });
}

/// The route name a call navigates to: `navigation.navigate(Screens.Detail, params)`,
/// `navigation.popTo("Detail")`, or a bare `navigate(...)` helper. A method like `push` or
/// `replace` is also an array/string/history method, so a member call only counts when its
/// receiver is named like a navigation object (`navigation`, `navigationRef`,
/// `this.props.navigation`); the route name must then be a string or an enum/constant
/// member, so `tags.push(tag)` and `history.push("/x")` are never read as navigation.
pub(crate) fn navigated_route_key(call: Node, source: &[u8]) -> Option<String> {
    let func = call.child_by_field_name("function")?;
    let is_navigation = match func.kind() {
        "identifier" => func.utf8_text(source).ok()? == "navigate",
        "member_expression" => {
            let method = field_text(func, "property", source)?;
            let receiver = func.child_by_field_name("object")?.utf8_text(source).ok()?;
            NAVIGATE_METHODS.contains(&method) && receiver.to_lowercase().contains("nav")
        }
        _ => false,
    };
    if !is_navigation {
        return None;
    }
    route_key(
        call.child_by_field_name("arguments")?.named_child(0)?,
        source,
    )
}
