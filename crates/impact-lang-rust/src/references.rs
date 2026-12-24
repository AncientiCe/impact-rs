//! What the code of a file uses.

use std::collections::HashMap;
use std::ops::Range;

use impact_core::followed::Follow;
use impact_core::receivers::Value;
use impact_core::{Bindings, EdgeKind, FileScope, RefDecl, RefTarget};
use tree_sitter::Node;

use crate::methods::{argument_type, concrete_type, impl_type_name, Methods};
use crate::types::named_children;
use crate::values::Values;
use crate::{field_text, join_path};

/// The rightmost identifier-like leaf in an expression: `validate` for `validate()`,
/// `charge` for `self.charge()` (a `field_expression`), `method` for `Type::method()` (a
/// `scoped_identifier`), `PaymentCreated` for `events::PaymentCreated { .. }` or
/// `&PaymentCreated`. Structural, not type-aware — it doesn't know what `self` or `Type`
/// resolve to, only the name written, which is exactly what the linker needs to match
/// against known symbol/contract names.
pub(crate) fn last_identifier_text<'a>(node: Node, source: &'a [u8]) -> Option<&'a str> {
    if matches!(
        node.kind(),
        "identifier" | "field_identifier" | "type_identifier"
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

/// Everything one file says about itself that a call site in it can be resolved against:
/// its imports and own declarations (`FileScope`), plus the declared type of each struct
/// field, which is what makes `self.service.charge()` resolvable rather than a guess.
pub(crate) struct FileContext<'t> {
    pub(crate) scope: FileScope,
    /// What `crate::` means in this file — see `crate_root`.
    pub(crate) crate_root: String,
    /// Each struct field's declared type as path segments — `["semantic", "Engine"]`
    /// for `semantic: semantic::Engine` — so the module the type lives in survives.
    pub(crate) field_types: HashMap<String, Vec<String>>,
    /// What each `let` and parameter holds, as the type's path segments joined by `::`.
    pub(crate) bindings: Bindings,
    /// The same, with the whole type as `normalized_type` writes it: `&str`, `Vec<u8>`.
    pub(crate) value_types: Bindings,
    /// The functions of this file's `impl` blocks.
    pub(crate) methods: Methods<'t>,
    /// Each method declared in an `impl` block here, by qualified path, mapped to the
    /// impl's type — what `self` is inside that method.
    pub(crate) impl_methods: HashMap<String, String>,
    /// What the expressions of this file are made of.
    pub(crate) values: Values<'t>,
}

/// Records every `impl` method in the file under the same qualified path `collect_refs`
/// gives it (the impl's type appended to the enclosing module prefix).
pub(crate) fn collect_impl_methods(
    node: Node,
    source: &[u8],
    prefix: &str,
    methods: &Methods,
    impl_methods: &mut HashMap<String, String>,
) {
    for method in methods.all.iter().filter(|m| m.body.is_some()) {
        impl_methods.insert(methods.path(method).into(), method.type_name.into());
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "impl_item" => {
                if let (Some(type_name), Some(body)) = (
                    impl_type_name(child, source),
                    child.child_by_field_name("body"),
                ) {
                    let impl_prefix = join_path(prefix, type_name);
                    let mut inner = body.walk();
                    for item in body.children(&mut inner) {
                        if item.kind() != "function_item" {
                            continue;
                        }
                        if let Some(name) = field_text(item, "name", source) {
                            let path = methods.path_of(item, &impl_prefix, name);
                            impl_methods.insert(path, type_name.into());
                        }
                    }
                    collect_impl_methods(body, source, &impl_prefix, methods, impl_methods);
                }
            }
            "mod_item" => {
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    let inner = join_path(prefix, name);
                    collect_impl_methods(body, source, &inner, methods, impl_methods);
                }
            }
            _ => collect_impl_methods(child, source, prefix, methods, impl_methods),
        }
    }
}

/// `name` on the type whose `impl` the function `from` sits in — what `self.name()` and
/// `Self::name()` mean there. `None` outside an `impl`.
///
/// Rust lets a type's inherent methods live in any module of its crate (`impl Session`
/// split across `session.rs` and `session_auth.rs`), so a name this file's own `impl`
/// blocks don't declare is looked for in the whole crate.
pub(crate) fn own_member(name: &str, from: &str, ctx: &FileContext) -> Option<(String, RefTarget)> {
    let type_name = ctx.impl_methods.get(from)?;
    let member = format!("{type_name}::{name}");
    let suffix = format!("::{member}");
    let here = ctx
        .impl_methods
        .keys()
        .map(|path| path.split_once('[').map_or(path.as_str(), |(path, _)| path))
        .any(|path| path == member || path.ends_with(&suffix));
    let module = if here {
        ctx.scope.module()
    } else {
        &ctx.crate_root
    };
    Some((member, RefTarget::Module(module.to_string())))
}

/// Maps each struct field name in this file to its declared type name, so a call through
/// a field (`self.service.charge()`) can be resolved via the type's own import rather
/// than falling back to the field name alone.
///
/// Keyed by field name across the whole file rather than per struct, because the struct at
/// a call site often isn't knowable (`s.field` on an untyped closure parameter). A name two
/// structs give different types is therefore no evidence, and is left out.
pub(crate) fn collect_field_types(root: Node, source: &[u8]) -> HashMap<String, Vec<String>> {
    let mut found = HashMap::new();
    collect_field_types_inner(root, source, &mut found);
    found
        .into_iter()
        .filter_map(|(name, declared)| Some((name, declared?)))
        .collect()
}

pub(crate) fn collect_field_types_inner(
    node: Node,
    source: &[u8],
    out: &mut HashMap<String, Option<Vec<String>>>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "field_declaration" {
            if let (Some(name), Some(type_node)) = (
                field_text(child, "name", source),
                child.child_by_field_name("type"),
            ) {
                let declared = base_type_segments(type_node, source);
                let agrees = out.get(name).is_none_or(|known| *known == declared);
                out.insert(name.to_string(), declared.filter(|_| agrees));
            }
            continue;
        }
        collect_field_types_inner(child, source, out);
    }
}

/// Records what each `let` and parameter in this file holds, where the code says so
/// plainly: an annotation (`let s: PaymentService = ...`, `route: &Router`), a struct
/// literal, a unit struct, or an associated-function call (`PaymentService::new()`). That
/// covers how a receiver acquires its type in most Rust call sites without doing type
/// inference — anything less obvious is recorded as unknown, and its method calls stay
/// `Opaque`.
///
/// `values` gets the same names with their whole types, for telling apart what a call may
/// be given (see `argument_type`).
pub(crate) fn collect_bindings(
    node: Node,
    source: &[u8],
    scope: &Range<usize>,
    out: &mut Bindings,
    values: &mut Bindings,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_item" => {
                collect_bindings(child, source, &child.byte_range(), out, values);
                continue;
            }
            "parameter" | "let_declaration" => {
                let name = child
                    .child_by_field_name("pattern")
                    .and_then(|p| binding_name(p, source));
                if let Some(name) = name {
                    let declared = child
                        .child_by_field_name("type")
                        .and_then(|t| base_type_segments(t, source))
                        .map(|segments| segments.join("::"))
                        .or_else(|| {
                            let value = child.child_by_field_name("value")?;
                            let name = expression_type_name(value, source)?;
                            Some(match constructed_in(value, source) {
                                Some(module) => format!("{module}::{name}"),
                                None => name.to_string(),
                            })
                        });
                    out.add(name, scope.clone(), child.start_byte(), declared);
                    let whole = match child.child_by_field_name("type") {
                        Some(declared) => concrete_type(declared, source),
                        None => child
                            .child_by_field_name("value")
                            .and_then(|value| argument_type(value, source, values)),
                    };
                    values.add(name, scope.clone(), child.start_byte(), whole);
                }
            }
            _ => {}
        }
        collect_bindings(child, source, scope, out, values);
    }
}

/// The name a simple pattern binds: `route`, `mut route`, `ref route`.
pub(crate) fn binding_name<'a>(pattern: Node, source: &'a [u8]) -> Option<&'a str> {
    match pattern.kind() {
        "identifier" => pattern.utf8_text(source).ok(),
        "mut_pattern" | "ref_pattern" => {
            let mut cursor = pattern.walk();
            let inner = pattern
                .named_children(&mut cursor)
                .find(|c| c.kind() == "identifier")?;
            inner.utf8_text(source).ok()
        }
        _ => None,
    }
}

/// The type an initializer expression obviously produces, or `None` when saying would
/// mean guessing.
pub(crate) fn expression_type_name<'a>(value: Node, source: &'a [u8]) -> Option<&'a str> {
    match value.kind() {
        // `PaymentService { .. }`
        "struct_expression" => value
            .child_by_field_name("name")
            .and_then(|n| base_type_name(n, source)),
        // `PaymentService::new(...)` — the qualifier names the type.
        "call_expression" => {
            let function = value.child_by_field_name("function")?;
            if function.kind() != "scoped_identifier" {
                return None;
            }
            let mut segments = Vec::new();
            path_segments(function.child_by_field_name("path")?, source, &mut segments);
            let last = segments.last()?;
            starts_uppercase(last).then(|| {
                // Borrowed from the source rather than the owned `segments`, so the
                // returned name outlives this function.
                function
                    .child_by_field_name("path")
                    .and_then(|p| rightmost_identifier(p, source))
            })?
        }
        // A bare unit struct: `let handler = PaymentHandler;`
        "identifier" | "type_identifier" => value
            .utf8_text(source)
            .ok()
            .filter(|text| starts_uppercase(text)),
        _ => None,
    }
}

/// The module a construction names its type through: `cookie` for
/// `cookie::CookieJar::new()`.
pub(crate) fn constructed_in(value: Node, source: &[u8]) -> Option<String> {
    let mut segments = Vec::new();
    match value.kind() {
        "call_expression" => {
            let function = value.child_by_field_name("function")?;
            path_segments(function.child_by_field_name("path")?, source, &mut segments);
        }
        "struct_expression" => {
            path_segments(value.child_by_field_name("name")?, source, &mut segments);
        }
        _ => {}
    }
    segments.pop();
    // `Shape::Circle { .. }` is a variant of a type, not a type in a module.
    let is_module = segments.last().is_some_and(|last| !starts_uppercase(last));
    is_module.then(|| segments.join("::"))
}

pub(crate) fn starts_uppercase(text: &str) -> bool {
    text.chars().next().is_some_and(char::is_uppercase)
}

/// The last identifier in a path node, borrowed from the source text.
pub(crate) fn rightmost_identifier<'a>(node: Node, source: &'a [u8]) -> Option<&'a str> {
    if node.kind() == "scoped_identifier" {
        return node
            .child_by_field_name("name")
            .and_then(|n| rightmost_identifier(n, source));
    }
    node.utf8_text(source).ok()
}

/// The bare type name inside whatever wrappers a field declaration uses — `PaymentService`
/// for `PaymentService`, `&PaymentService`, `Arc<PaymentService>`, `Option<PaymentService>`.
/// The first `type_identifier` in the subtree is that name for every shape this handles;
/// a generic container's own name is a `type_identifier` too, so `Arc<T>` yields `Arc`
/// only when it has no inner named type, which resolves to nothing and is harmless.
pub(crate) fn base_type_name<'a>(node: Node, source: &'a [u8]) -> Option<&'a str> {
    if node.kind() == "generic_type" {
        if let Some(arguments) = node.child_by_field_name("type_arguments") {
            if let Some(inner) = base_type_name(arguments, source) {
                return Some(inner);
            }
        }
    }
    if node.kind() == "type_identifier" {
        return node.utf8_text(source).ok();
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if let Some(found) = base_type_name(child, source) {
            return Some(found);
        }
    }
    None
}

/// Generic types that hand out what they hold: smart pointers, locks and their guards,
/// `Option`, and the shared-state extractors of axum and actix.
pub(crate) const WRAPPERS: &[&str] = &[
    "Arc",
    "Box",
    "Cell",
    "Cow",
    "Data",
    "Extension",
    "LazyLock",
    "Mutex",
    "MutexGuard",
    "OnceCell",
    "OnceLock",
    "Option",
    "Pin",
    "Rc",
    "Ref",
    "RefCell",
    "RefMut",
    "RwLock",
    "RwLockReadGuard",
    "RwLockWriteGuard",
    "State",
];

/// `base_type_name` with the type's own path kept: `["semantic", "Engine"]` for
/// `Arc<semantic::Engine>`, `["Engine"]` for `&Engine`.
///
/// Only wrappers whose methods are mostly their content's are looked through. A call on a
/// `Vec<Item>` or a `Deserializer<Value>` is a call on the container.
pub(crate) fn base_type_segments(node: Node, source: &[u8]) -> Option<Vec<String>> {
    if node.kind() == "generic_type" {
        let mut outer = Vec::new();
        path_segments(node, source, &mut outer);
        if !outer.last().is_some_and(|t| WRAPPERS.contains(&t.as_str())) {
            return Some(outer);
        }
        if let Some(arguments) = node.child_by_field_name("type_arguments") {
            if let Some(inner) = base_type_segments(arguments, source) {
                return Some(inner);
            }
        }
    }
    match node.kind() {
        "type_identifier" => return node.utf8_text(source).ok().map(|t| vec![t.to_string()]),
        "scoped_type_identifier" => {
            let mut segments = Vec::new();
            if let Some(path) = node.child_by_field_name("path") {
                path_segments(path, source, &mut segments);
            }
            let name = node.child_by_field_name("name")?.utf8_text(source).ok()?;
            segments.push(name.to_string());
            return Some(segments);
        }
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if let Some(found) = base_type_segments(child, source) {
            return Some(found);
        }
    }
    None
}

/// Where a field's declared type lives. A bare type name resolves through this file's
/// imports and declarations; a path (`semantic::Engine`) names its module outright, and
/// that module's leading segment resolves the same way — a `mod semantic;` here or a
/// `use crate::service::semantic;` — before the rest of the path is appended to it.
pub(crate) fn field_type_target(segments: &[String], ctx: &FileContext) -> RefTarget {
    let Some((type_name, module)) = segments.split_last() else {
        return RefTarget::Opaque;
    };
    let Some(first) = module.first() else {
        return ctx.scope.qualified(type_name);
    };
    if matches!(first.as_str(), "crate" | "self" | "super") {
        return qualifier_target(module, ctx);
    }
    match ctx.scope.qualified(first) {
        RefTarget::Module(base) => RefTarget::Module(prepend_module(&base, &module.join("::"))),
        _ => RefTarget::Module(module.join("::")),
    }
}

/// The name and target of a call, given its callee expression.
///
/// The shapes that carry evidence: a bare name the file imports or declares, a path
/// (`crate::repo::save`, `PaymentService::charge`) whose qualifier normalizes to a module,
/// `self.method()`, and a method on something whose type this file declares — a field, a
/// parameter, a `let` (see `receiver_type`). Anything else, a chained call say, is
/// `Opaque`, because the receiver's type needs the type inference this adapter deliberately
/// doesn't do.
pub(crate) fn callee_ref<'t>(
    func: Node<'t>,
    from: &str,
    source: &[u8],
    ctx: &FileContext<'t>,
) -> Option<(String, RefTarget)> {
    match func.kind() {
        // `foo::<T>()` — the turbofish wraps the real callee one level down.
        "generic_function" => callee_ref(func.child_by_field_name("function")?, from, source, ctx),
        "scoped_identifier" => {
            let name = field_text(func, "name", source)?;
            let Some(qualifier) = func.child_by_field_name("path") else {
                return Some((name.to_string(), RefTarget::Opaque));
            };
            let known = type_qualified_ref(qualifier, name, from, source, ctx);
            // Which of several `From` is meant, its argument says, and a variant isn't a
            // function.
            if matches!(name, "from" | "try_from") || starts_uppercase(name) {
                return Some(known);
            }
            Some(match ctx.values.value(func) {
                Value::Member(of, _) => followed(*of, func, name, known, ctx),
                _ => known,
            })
        }
        "field_expression" => {
            let name = field_text(func, "field", source)?;
            let receiver = func.child_by_field_name("value")?;
            Some(method_ref(receiver, name, from, source, ctx))
        }
        "identifier" => {
            let name = func.utf8_text(source).ok()?;
            // A closure, which isn't what the project has under that name.
            if ctx.values.is_local(func) {
                return None;
            }
            Some(bare_ref(name, ctx))
        }
        _ => {
            let name = last_identifier_text(func, source)?;
            Some((name.to_string(), RefTarget::Opaque))
        }
    }
}

/// A bare name, recorded the way the module it comes from spells it.
pub(crate) fn bare_ref(name: &str, ctx: &FileContext) -> (String, RefTarget) {
    let original = ctx.scope.original_name(name);
    match ctx.scope.bare(name) {
        // Nothing stands in front of the name, so it can't be a method.
        RefTarget::Module(module) => (format!("::{original}"), RefTarget::Module(module)),
        target => (original.to_string(), target),
    }
}

/// `receiver.name()`: the method of the receiver's type, which the linker finds. What this
/// file says about it counts if it can't.
fn method_ref<'t>(
    receiver: Node<'t>,
    name: &str,
    from: &str,
    source: &[u8],
    ctx: &FileContext<'t>,
) -> (String, RefTarget) {
    let known = if receiver.kind() == "self" {
        own_member(name, from, ctx).unwrap_or_else(|| (name.to_string(), ctx.scope.own()))
    } else {
        match receiver_type(receiver, source, ctx) {
            Some(segments) => typed_member_ref(&segments, name, from, ctx),
            None => untyped_method(name),
        }
    };
    followed(ctx.values.value(receiver), receiver, name, known, ctx)
}

/// The method `name` of `of`, used at `at`, with what is known about it without its type.
fn followed<'t>(
    of: Value,
    at: Node<'t>,
    name: &str,
    (to_name, otherwise): (String, RefTarget),
    ctx: &FileContext<'t>,
) -> (String, RefTarget) {
    if of == Value::Unknown {
        return (to_name, otherwise);
    }
    let follow = Follow {
        module: ctx.values.types.names.module(at.start_byte()).to_string(),
        types: ctx.values.around(at),
        of,
        member: name.to_string(),
        is_called: true,
        otherwise: Some(Box::new(otherwise)),
    };
    (to_name, RefTarget::Follow(Box::new(follow)))
}

/// Records that the code at `at` reads or sets the field `name` of `of`.
fn emit_field<'t>(
    of: Value,
    at: Node<'t>,
    name: &str,
    from: &str,
    ctx: &FileContext<'t>,
    out: &mut Vec<RefDecl>,
) {
    // The parts of a tuple have no names, and aren't indexed.
    if of == Value::Unknown || name.starts_with(|c: char| c.is_ascii_digit()) {
        return;
    }
    out.push(RefDecl {
        from_qualified_path: from.to_string(),
        to_name: name.to_string(),
        kind: EdgeKind::References,
        to_target: RefTarget::Follow(Box::new(Follow {
            module: ctx.values.types.names.module(at.start_byte()).to_string(),
            types: ctx.values.around(at),
            of,
            member: name.to_string(),
            is_called: false,
            otherwise: None,
        })),
    });
}

/// Records the fields that a struct expression sets or a struct pattern reads.
fn emit_named_fields<'t>(
    node: Node<'t>,
    source: &[u8],
    from: &str,
    ctx: &FileContext<'t>,
    out: &mut Vec<RefDecl>,
) {
    let (path, fields) = match node.kind() {
        "struct_expression" => (
            node.child_by_field_name("name"),
            node.child_by_field_name("body").map(named_children),
        ),
        _ => (node.child_by_field_name("type"), Some(named_children(node))),
    };
    let Some(path) = path.filter(|path| !ctx.values.is_case(*path)) else {
        return;
    };
    let of = ctx.values.matched(path);
    for field in fields.into_iter().flatten() {
        let name = match field.kind() {
            "field_initializer" => field_text(field, "field", source),
            "field_pattern" => field_text(field, "name", source),
            "shorthand_field_initializer" => {
                let name = named_children(field).pop();
                name.and_then(|name| name.utf8_text(source).ok())
            }
            _ => None,
        };
        if let Some(name) = name {
            emit_field(of.clone(), node, name, from, ctx, out);
        }
    }
}

/// A method call on something of unknown type.
pub(crate) fn untyped_method(name: &str) -> (String, RefTarget) {
    let target = if STD_METHODS.contains(&name) {
        RefTarget::Builtin
    } else {
        RefTarget::Opaque
    };
    (name.to_string(), target)
}

/// The path segments of a receiver's type: a `let` or parameter's own, or a field's.
///
/// The field's owner doesn't have to be `self`: in `app.blocking(|s| s.semantic.search())`
/// the closure parameter `s` has no type this adapter can read, but the field name alone
/// still finds the declaration (see `collect_field_types` for why a name is enough).
pub(crate) fn receiver_type(
    receiver: Node,
    source: &[u8],
    ctx: &FileContext,
) -> Option<Vec<String>> {
    match receiver.kind() {
        "identifier" => binding_type(receiver.utf8_text(source).ok()?, receiver, ctx),
        "field_expression" => ctx
            .field_types
            .get(field_text(receiver, "field", source)?)
            .cloned(),
        _ => None,
    }
}

/// The type the name `name`, read at `at`, was bound to. A name no binding covers can still
/// be a `static` or an imported type.
pub(crate) fn binding_type(name: &str, at: Node, ctx: &FileContext) -> Option<Vec<String>> {
    match ctx.bindings.get(name, at.start_byte()) {
        Some(bound) => bound.map(|t| t.split("::").map(str::to_string).collect()),
        None => ctx.scope.knows(name).then(|| vec![name.to_string()]),
    }
}

/// `name` as a member of the type at `segments`.
pub(crate) fn typed_member_ref(
    segments: &[String],
    name: &str,
    from: &str,
    ctx: &FileContext,
) -> (String, RefTarget) {
    let Some((type_name, module)) = segments.split_last() else {
        return untyped_method(name);
    };
    if type_name == "Self" {
        return own_member(name, from, ctx).unwrap_or_else(|| untyped_method(name));
    }
    let original = ctx.scope.original_name(type_name);
    if !module.is_empty() {
        return match field_type_target(segments, ctx) {
            target @ RefTarget::Module(_) => (format!("{type_name}::{name}"), target),
            _ => untyped_method(name),
        };
    }
    match type_target(type_name, ctx) {
        Some(target) => (format!("{original}::{name}"), target),
        // A generic parameter or a standard type: a trait of this project may still give
        // it the method.
        None => untyped_method(name),
    }
}

/// Where a type named without a path comes from: an import, this file, or this file's only
/// glob import (`use super::*;`).
pub(crate) fn type_target(type_name: &str, ctx: &FileContext) -> Option<RefTarget> {
    match ctx.scope.qualified(type_name) {
        RefTarget::Module(module) => Some(RefTarget::Module(module)),
        _ if STD_TYPES.contains(&type_name) || type_name.len() == 1 => None,
        _ => ctx
            .scope
            .only_wildcard()
            .map(|module| RefTarget::Module(module.to_string())),
    }
}

/// Types every Rust file has without importing them, or that are imported from `std` often
/// enough that a project's own `impl` for one says nothing about a call on it.
pub(crate) const STD_TYPES: &[&str] = &[
    "String", "Vec", "Option", "Result", "Box", "Rc", "Arc", "Cell", "RefCell", "Mutex", "RwLock",
    "HashMap", "HashSet", "BTreeMap", "BTreeSet", "VecDeque", "Cow", "Path", "PathBuf", "OsStr",
    "OsString", "Duration", "Instant", "Some", "None", "Ok", "Err",
];

/// Methods of the standard library's everyday types and traits.
pub(crate) const STD_METHODS: &[&str] = &[
    "all",
    "and_then",
    "any",
    "append",
    "arg",
    "args",
    "as_bytes",
    "as_deref",
    "as_mut",
    "as_ref",
    "as_slice",
    "as_str",
    "borrow",
    "borrow_mut",
    "bytes",
    "chain",
    "chars",
    "clear",
    "clone",
    "cloned",
    "cmp",
    "collect",
    "contains",
    "contains_key",
    "copied",
    "count",
    "drain",
    "elapsed",
    "ends_with",
    "entry",
    "enumerate",
    "eq",
    "err",
    "exists",
    "expect",
    "extend",
    "file_name",
    "filter",
    "filter_map",
    "find",
    "find_map",
    "first",
    "flat_map",
    "flatten",
    "flush",
    "fmt",
    "fold",
    "for_each",
    "get",
    "get_mut",
    "hash",
    "insert",
    "into",
    "into_inner",
    "into_iter",
    "is_empty",
    "is_err",
    "is_none",
    "is_ok",
    "is_some",
    "iter",
    "iter_mut",
    "join",
    "keys",
    "last",
    "len",
    "lines",
    "lock",
    "map",
    "map_err",
    "matches",
    "max",
    "min",
    "next",
    "ok",
    "ok_or",
    "ok_or_else",
    "or_else",
    "parent",
    "parse",
    "peek",
    "poll",
    "pop",
    "position",
    "push",
    "push_str",
    "read",
    "read_to_string",
    "recv",
    "remove",
    "replace",
    "resize",
    "retain",
    "rev",
    "send",
    "skip",
    "sort",
    "sort_by",
    "spawn",
    "split",
    "splitn",
    "starts_with",
    "stderr",
    "stdin",
    "stdout",
    "sum",
    "swap",
    "take",
    "to_owned",
    "to_string",
    "to_vec",
    "trim",
    "truncate",
    "try_from",
    "try_into",
    "unwrap",
    "unwrap_or",
    "unwrap_or_default",
    "unwrap_or_else",
    "values",
    "wait",
    "with_capacity",
    "write",
    "write_all",
    "zip",
];

/// Flattens a path expression into its segments: `["crate", "repo"]` for `crate::repo`,
/// `["Router"]` for `Router::<()>`.
pub(crate) fn path_segments(node: Node, source: &[u8], out: &mut Vec<String>) {
    if matches!(node.kind(), "scoped_identifier" | "scoped_type_identifier") {
        if let Some(path) = node.child_by_field_name("path") {
            path_segments(path, source, out);
        }
        if let Some(name) = node.child_by_field_name("name") {
            path_segments(name, source, out);
        }
        return;
    }
    if node.kind() == "generic_type" {
        if let Some(inner) = node.child_by_field_name("type") {
            path_segments(inner, source, out);
        }
        return;
    }
    if let Ok(text) = node.utf8_text(source) {
        out.push(text.to_string());
    }
}

/// Turns a call's qualifier segments into a module, normalizing the crate-relative
/// prefixes this adapter's `module_prefix` doesn't use (`crate::`, `self::`, `super::`)
/// and letting an imported or locally-declared leading name win over reading the whole
/// qualifier as a path — `PaymentService::charge()` names a type, not a module, and only
/// this file's `use` says where that type lives.
///
/// A qualifier that resolves to no module in this project (`std::mem::swap`, `Vec::new`)
/// deliberately yields a `Module` that matches nothing, so the linker drops the edge
/// rather than falling back to the name alone.
pub(crate) fn qualifier_target(segments: &[String], ctx: &FileContext) -> RefTarget {
    let Some(first) = segments.first() else {
        return RefTarget::Opaque;
    };
    let rest = || segments[1..].join("::");
    match first.as_str() {
        "crate" => RefTarget::Module(prepend_module(&ctx.crate_root, &rest())),
        "self" => RefTarget::Module(prepend_module(ctx.scope.module(), &rest())),
        "super" => {
            // Each leading `super` climbs one module: `super::super::format` from
            // `api::rows` is the crate root's `format`.
            let mut parent: Vec<&str> = ctx
                .scope
                .module()
                .split("::")
                .filter(|s| !s.is_empty())
                .collect();
            let climbs = segments.iter().take_while(|s| *s == "super").count();
            parent.truncate(parent.len().saturating_sub(climbs));
            RefTarget::Module(prepend_module(
                &parent.join("::"),
                &segments[climbs..].join("::"),
            ))
        }
        _ => match ctx.scope.qualified(first) {
            // `body::Body`, where `body` was imported from (or declared in) `base`.
            RefTarget::Module(base) if starts_uppercase(first) => RefTarget::Module(base),
            RefTarget::Module(base) => {
                let path = [
                    &[ctx.scope.original_name(first).to_string()],
                    &segments[1..],
                ]
                .concat();
                RefTarget::Module(prepend_module(&base, &path.join("::")))
            }
            _ => RefTarget::Module(segments.join("::")),
        },
    }
}

pub(crate) fn prepend_module(base: &str, rest: &str) -> String {
    match (base.is_empty(), rest.is_empty()) {
        (true, _) => rest.to_string(),
        (false, true) => base.to_string(),
        (false, false) => format!("{base}::{rest}"),
    }
}

/// The name and target of a name found in a macro's flat token stream. There's no parse
/// tree to read here (see `scan_macro_calls`), only the tokens in front of the name: a `::`
/// run is a path qualifier, a `.` makes it a method call on the token before it, and
/// neither means a bare name.
pub(crate) fn macro_ref<'t>(
    ident: Node<'t>,
    from: &str,
    source: &[u8],
    ctx: &FileContext<'t>,
) -> (String, RefTarget) {
    let name = ident.utf8_text(source).unwrap_or_default();
    let mut segments: Vec<String> = Vec::new();
    let mut previous = ident.prev_sibling();
    while let Some(separator) = previous {
        match separator.utf8_text(source) {
            Ok("::") => {}
            Ok(".") if segments.is_empty() => {
                return separator
                    .prev_sibling()
                    .map(|receiver| macro_method_ref(receiver, name, from, source, ctx))
                    .unwrap_or_else(|| untyped_method(name));
            }
            _ => break,
        }
        let Some(segment) = separator.prev_sibling() else {
            break;
        };
        // `Query::<T>::from_request`: the tokens between the angle brackets aren't part of
        // the path.
        if segment.utf8_text(source) == Ok(">") {
            let mut opening = segment.prev_sibling();
            while let Some(token) = opening.filter(|t| t.utf8_text(source) != Ok("<")) {
                opening = token.prev_sibling();
            }
            previous = opening.and_then(|t| t.prev_sibling());
            if previous.is_some_and(|p| p.utf8_text(source) == Ok("::")) {
                continue;
            }
            break;
        }
        let Ok(text) = segment.utf8_text(source) else {
            break;
        };
        segments.push(text.to_string());
        previous = segment.prev_sibling();
    }

    if segments.is_empty() {
        return bare_ref(name, ctx);
    }
    segments.reverse();
    path_ref(&segments, name, from, ctx)
}

/// `receiver.name` inside a macro: `self.name`, `binding.name`, or `anything.field.name`.
pub(crate) fn macro_method_ref<'t>(
    receiver: Node<'t>,
    name: &str,
    from: &str,
    source: &[u8],
    ctx: &FileContext<'t>,
) -> (String, RefTarget) {
    let known = macro_method_known(receiver, name, from, source, ctx);
    followed(ctx.values.token(receiver), receiver, name, known, ctx)
}

/// `macro_method_ref`, as far as this file says it.
fn macro_method_known(
    receiver: Node,
    name: &str,
    from: &str,
    source: &[u8],
    ctx: &FileContext,
) -> (String, RefTarget) {
    let Ok(text) = receiver.utf8_text(source) else {
        return untyped_method(name);
    };
    let is_field = receiver
        .prev_sibling()
        .is_some_and(|p| p.utf8_text(source) == Ok("."));
    if text == "self" && !is_field {
        return own_member(name, from, ctx).unwrap_or_else(|| (name.to_string(), ctx.scope.own()));
    }
    let segments = if is_field {
        ctx.field_types.get(text).cloned()
    } else {
        binding_type(text, receiver, ctx)
    };
    match segments {
        Some(segments) => typed_member_ref(&segments, name, from, ctx),
        None => untyped_method(name),
    }
}

/// Walks the same item shapes as `walk`, but descends into function bodies (which `walk`
/// deliberately doesn't) to find `call_expression`s, recording each as a `RefDecl` from
/// the enclosing function. `current_fn` is `None` outside any function body, so a call
/// expression found there (e.g. in a `const` initializer) is silently unattributed
/// rather than mis-attributed.
pub(crate) fn collect_refs<'t>(
    node: Node<'t>,
    source: &[u8],
    prefix: &str,
    current_fn: Option<&str>,
    ctx: &FileContext<'t>,
    out: &mut Vec<RefDecl>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_item" => {
                if let Some(name) = field_text(child, "name", source) {
                    // A function inside a function is no symbol of its own (see `walk`): what
                    // it calls, the function around it depends on.
                    let qualified = current_fn
                        .map_or_else(|| ctx.methods.path_of(child, prefix, name), str::to_string);
                    for signature in ["parameters", "return_type"] {
                        if let Some(types) = child.child_by_field_name(signature) {
                            emit_type_refs(types, source, &qualified, ctx, out);
                        }
                    }
                    if let Some(body) = child.child_by_field_name("body") {
                        collect_refs(body, source, prefix, Some(&qualified), ctx, out);
                    }
                }
            }
            // A macro whose arguments can be read like those of a call (see `opened`).
            "call_expression" if ctx.values.is_macro(child) => {
                if let Some(args) = child.child_by_field_name("arguments") {
                    collect_refs(args, source, prefix, current_fn, ctx, out);
                }
            }
            "field_expression" => {
                let field = field_text(child, "field", source);
                let of = child.child_by_field_name("value");
                // `rows.collect::<Vec<_>>()` calls it.
                let is_called = node.kind() == "generic_function";
                if let (Some(from), Some(field), Some(of), false) =
                    (current_fn, field, of, is_called)
                {
                    emit_field(ctx.values.value(of), child, field, from, ctx, out);
                }
                collect_refs(child, source, prefix, current_fn, ctx, out);
            }
            "call_expression" => {
                if let (Some(from), Some(func)) =
                    (current_fn, child.child_by_field_name("function"))
                {
                    if let Some((mut to_name, to_target)) = callee_ref(func, from, source, ctx) {
                        // `Body::from(text)`: which `From` this is, the argument says.
                        let is_associated = func.kind() == "scoped_identifier"
                            && matches!(to_target, RefTarget::Module(_))
                            && !to_name.starts_with("::");
                        if let Some(argument) = child
                            .child_by_field_name("arguments")
                            .filter(|arguments| is_associated && arguments.named_child_count() == 1)
                            .and_then(|arguments| arguments.named_child(0))
                            .and_then(|a| argument_type(a, source, &ctx.value_types))
                        {
                            to_name = format!("{to_name}({argument})");
                        }
                        out.push(RefDecl {
                            from_qualified_path: from.to_string(),
                            to_name,
                            kind: EdgeKind::Calls,
                            to_target,
                        });
                    }
                }
                // A chained call hides a whole call in its callee rather than its
                // arguments: `build().charge()` calls `build` too. A path callee
                // (`ClientMessage::Ping(..)`) hides nothing but its own qualifier, which
                // the call edge above already accounts for.
                if let Some(callee) = child
                    .child_by_field_name("function")
                    .filter(|callee| !is_path_callee(*callee))
                {
                    collect_refs(callee, source, prefix, current_fn, ctx, out);
                }
                if let Some(args) = child.child_by_field_name("arguments") {
                    collect_refs(args, source, prefix, current_fn, ctx, out);
                }
            }
            "impl_item" => {
                if let (Some(type_name), Some(body)) = (
                    impl_type_name(child, source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, type_name);
                    collect_refs(body, source, &new_prefix, current_fn, ctx, out);
                }
            }
            "mod_item" | "trait_item" => {
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, name);
                    collect_refs(body, source, &new_prefix, current_fn, ctx, out);
                }
            }
            "macro_invocation" => {
                // Macro arguments (`assert!(handler.charge())`, `assert_eq!(...)`,
                // `vec![...]`) are NOT parsed into `call_expression`/`field_expression`
                // nodes — tree-sitter can't know what a macro does with its tokens, so a
                // macro's `token_tree` is a flat, unstructured token sequence. Ordinary
                // recursion here would find nothing, silently missing calls, which is
                // wrong given how common `assert!(some_call())` is in tests specifically
                // — the one place this tool most needs to see through. So macro bodies
                // get their own scan instead of the structured `call_expression` walk.
                if let Some(from) = current_fn {
                    let mut mc = child.walk();
                    for grandchild in child.children(&mut mc) {
                        if grandchild.kind() == "token_tree" {
                            scan_macro_calls(grandchild, source, from, ctx, out);
                        }
                    }
                }
            }
            // An import inside a function body names a path without using it.
            "use_declaration" => {}
            // A path used as a value rather than called: a unit variant
            // (`ClientMessage::Leave`), a variant or associated function handed on as a
            // value (`.map(ClientMessage::Ping)`), or the pattern of an `if let`/`let`.
            "scoped_identifier" => {
                if let Some(from) = current_fn {
                    emit_path_ref(child, source, from, ctx, out);
                }
            }
            // A bare name handed on as a value — `.map(render_row)`, `let f = render_row;`.
            // Only a name this file imports or declares counts: a local or parameter that
            // happens to share a function's name resolves nowhere here and is dropped.
            "identifier" if is_value_position(child) => {
                if let (Some(from), Ok(name)) = (current_fn, child.utf8_text(source)) {
                    let is_local = ctx.bindings.get(name, child.start_byte()).is_some();
                    if let ((to_name, to_target @ RefTarget::Module(_)), false) =
                        (bare_ref(name, ctx), is_local)
                    {
                        out.push(RefDecl {
                            from_qualified_path: from.to_string(),
                            to_name,
                            kind: EdgeKind::References,
                            to_target,
                        });
                    }
                }
            }
            // A struct-variant literal (`ClientMessage::Join { room }`) or pattern outside
            // a match arm (`if let ClientMessage::Join { room } = msg`). The name is a
            // `scoped_type_identifier`, not a call, so nothing else would see it; the
            // fields can still hold calls, so everything but the name is walked as usual.
            "struct_expression" | "struct_pattern" => {
                let name_field = if child.kind() == "struct_expression" {
                    "name"
                } else {
                    "type"
                };
                let name = child.child_by_field_name(name_field);
                if let (Some(from), Some(name)) = (current_fn, name) {
                    emit_type_refs(name, source, from, ctx, out);
                    emit_named_fields(child, source, from, ctx, out);
                }
                let mut fields = child.walk();
                for field in child.children(&mut fields) {
                    if Some(field) != name {
                        collect_refs(field, source, prefix, current_fn, ctx, out);
                    }
                }
            }
            // A type named inside a body: a `let` annotation, a generic argument, a cast.
            "type_identifier" | "scoped_type_identifier" => {
                if let Some(from) = current_fn {
                    emit_type_refs(child, source, from, ctx, out);
                }
            }
            "match_pattern" => {
                // `Enum::Variant` (and `Enum::Variant(..)`) inside a match arm's pattern
                // parses as a `scoped_identifier` — its whole text is exactly the
                // `Enum::Variant` shape `Resolver`'s "last two segments" tier resolves,
                // so this needs no special-casing beyond finding those nodes. A pattern
                // has no calls to find, but the guard after it does.
                let guard = child.child_by_field_name("condition");
                if let Some(from) = current_fn {
                    let mut parts = child.walk();
                    for part in child.children(&mut parts) {
                        if Some(part) != guard {
                            emit_variant_refs(part, source, from, ctx, out);
                            emit_matched_fields(part, source, from, ctx, out);
                        }
                    }
                }
                // Walked from the pattern, not from the guard, whose own node may be the
                // call itself.
                if guard.is_some() {
                    collect_refs(child, source, prefix, current_fn, ctx, out);
                }
            }
            _ => {
                collect_refs(child, source, prefix, current_fn, ctx, out);
            }
        }
    }
}

/// Records the fields that the struct patterns in the pattern of a match arm read.
fn emit_matched_fields<'t>(
    node: Node<'t>,
    source: &[u8],
    from: &str,
    ctx: &FileContext<'t>,
    out: &mut Vec<RefDecl>,
) {
    if node.kind() == "struct_pattern" {
        emit_named_fields(node, source, from, ctx, out);
    }
    for inner in named_children(node) {
        emit_matched_fields(inner, source, from, ctx, out);
    }
}

/// Finds every `scoped_identifier` (`Enum::Variant`) within a match arm's pattern and
/// records it as a `References` edge from the enclosing function — including inside an
/// or-pattern (`Pending | Failed(_)`), which just means more than one match here. Stops
/// descending once it matches one, since a `scoped_identifier`'s own children (the two
/// `identifier`s either side of `::`) aren't further patterns to find.
pub(crate) fn emit_variant_refs(
    node: Node,
    source: &[u8],
    from: &str,
    ctx: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    // A struct-variant pattern (`ClientMessage::Join { room }`) names its variant with a
    // `scoped_type_identifier` instead — the same `Enum::Variant` text either way.
    if matches!(node.kind(), "scoped_identifier" | "scoped_type_identifier") {
        if let Ok(text) = node.utf8_text(source) {
            // `Self::Failed` inside the enum's own `impl`.
            if let Some((to_name, to_target)) = text
                .strip_prefix("Self::")
                .and_then(|name| own_member(name, from, ctx))
            {
                out.push(RefDecl {
                    from_qualified_path: from.to_string(),
                    to_name,
                    kind: EdgeKind::References,
                    to_target,
                });
                return;
            }
            out.push(RefDecl {
                from_qualified_path: from.to_string(),
                to_name: text.to_string(),
                kind: EdgeKind::References,
                // An `Enum::Variant` pattern already names its own scope — that *is* the
                // evidence, and it resolves on the linker's last-two-segments tier.
                to_target: RefTarget::Unscoped,
            });
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        emit_variant_refs(child, source, from, ctx, out);
    }
}

/// Records a path that names something without calling it (`ClientMessage::Leave`,
/// `ClientMessage::Join { .. }`) as a `References` edge from the enclosing function,
/// resolved through the file's imports exactly like a call to the same path would be —
/// so `use proto::ClientMessage` ties it to that crate's enum, and a path that resolves
/// outside the project (`u32::MAX`, `std::f64::consts::PI`) drops out in the linker.
pub(crate) fn emit_path_ref(
    path: Node,
    source: &[u8],
    from: &str,
    ctx: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    let (Some(qualifier), Some(name)) = (
        path.child_by_field_name("path"),
        path.child_by_field_name("name")
            .and_then(|n| n.utf8_text(source).ok()),
    ) else {
        return;
    };
    let (to_name, to_target) = type_qualified_ref(qualifier, name, from, source, ctx);
    out.push(RefDecl {
        from_qualified_path: from.to_string(),
        to_name,
        kind: EdgeKind::References,
        to_target,
    });
}

/// The name and target for a path whose qualifier is `qualifier` and whose last segment
/// is `name` — `store_core::Store` and `open` for `store_core::Store::open`.
///
/// When the qualifier ends in a type (an uppercase segment), the type stays with the name
/// (`Store::open`) and only the segments before it become the module. A path names a type
/// where it's visible, which isn't necessarily where it's declared: `pub use store::*;` at
/// a crate root lets `store_core::Store` reach a type indexed under `store_core`'s `store`
/// module, so reading `Store` as a module segment would demand a module run the
/// declaration's path doesn't have. The linker matches a type-qualified name anywhere under
/// its module (see `Resolver::in_module`), which keeps the type as evidence without
/// requiring it to sit directly in the module the path spells out.
pub(crate) fn type_qualified_ref(
    qualifier: Node,
    name: &str,
    from: &str,
    source: &[u8],
    ctx: &FileContext,
) -> (String, RefTarget) {
    let mut segments = Vec::new();
    path_segments(qualifier, source, &mut segments);
    path_ref(&segments, name, from, ctx)
}

/// `type_qualified_ref` for a qualifier already split into segments.
pub(crate) fn path_ref(
    segments: &[String],
    name: &str,
    from: &str,
    ctx: &FileContext,
) -> (String, RefTarget) {
    match segments {
        [only] if only == "Self" => {
            own_member(name, from, ctx).unwrap_or_else(|| (name.to_string(), RefTarget::Opaque))
        }
        [type_name] if starts_uppercase(type_name) => {
            let original = ctx.scope.original_name(type_name);
            let member = format!("{original}::{name}");
            match type_target(type_name, ctx) {
                Some(target) => (member, target),
                None if STD_TYPES.contains(&type_name.as_str()) => (member, RefTarget::Builtin),
                None => (member, RefTarget::Opaque),
            }
        }
        [module @ .., type_name] if !module.is_empty() && starts_uppercase(type_name) => (
            format!("{type_name}::{name}"),
            qualifier_target(module, ctx),
        ),
        _ => (format!("::{name}"), qualifier_target(segments, ctx)),
    }
}

/// Records every type a signature or type expression names as a `References` edge from
/// `from` — so a function that only takes an imported struct as a parameter still depends
/// on the file declaring it. Only a name an import or a same-file declaration stands
/// behind counts: `String`, `Vec` or a generic parameter `T` resolves nowhere in this
/// file, and matching those by name alone would tie every signature to any project type
/// that happens to share the name.
pub(crate) fn emit_type_refs(
    node: Node,
    source: &[u8],
    from: &str,
    ctx: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    match node.kind() {
        "type_identifier" => {
            let Ok(name) = node.utf8_text(source) else {
                return;
            };
            if let (to_name, to_target @ RefTarget::Module(_)) = bare_ref(name, ctx) {
                out.push(RefDecl {
                    from_qualified_path: from.to_string(),
                    to_name,
                    kind: EdgeKind::References,
                    to_target,
                });
            }
        }
        "scoped_type_identifier" => emit_path_ref(node, source, from, ctx, out),
        _ => {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                emit_type_refs(child, source, from, ctx, out);
            }
        }
    }
}

/// Whether an identifier stands where a value is passed on rather than bound or
/// dereferenced: a call argument, or the initializer of a `let`. A receiver (`ids.iter()`)
/// or a pattern (`let ids = ..`) names a local, never the function a signature change
/// would break.
pub(crate) fn is_value_position(identifier: Node) -> bool {
    let Some(parent) = identifier.parent() else {
        return false;
    };
    match parent.kind() {
        "arguments" => true,
        "let_declaration" => parent
            .child_by_field_name("value")
            .is_some_and(|value| value == identifier),
        _ => false,
    }
}

/// Whether a call's callee is a plain path (`Type::method`, `module::func::<T>`), which
/// holds no nested call for `collect_refs` to find.
pub(crate) fn is_path_callee(callee: Node) -> bool {
    match callee.kind() {
        "scoped_identifier" => true,
        "generic_function" => callee
            .child_by_field_name("function")
            .is_some_and(|inner| inner.kind() == "scoped_identifier"),
        _ => false,
    }
}

/// Scans a macro's flat token sequence for `name(` / `name.method(` shapes: any
/// identifier-like token immediately followed (as its next sibling) by a
/// parenthesized `token_tree` is treated as a call to that name. Recurses into nested
/// token trees (nested macro/call arguments) to catch calls at any depth.
pub(crate) fn scan_macro_calls<'t>(
    node: Node<'t>,
    source: &[u8],
    from: &str,
    ctx: &FileContext<'t>,
    out: &mut Vec<RefDecl>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "identifier" {
            if let Some(reference) = macro_value_ref(child, source, from, ctx) {
                out.push(reference);
            }
        }
        if matches!(child.kind(), "identifier" | "field_identifier") {
            if let Some(sibling) = child.next_sibling() {
                if sibling.kind() == "token_tree"
                    && sibling.child(0).is_some_and(|c| c.kind() == "(")
                {
                    let (to_name, to_target) = macro_ref(child, from, source, ctx);
                    out.push(RefDecl {
                        from_qualified_path: from.to_string(),
                        to_name,
                        kind: EdgeKind::Calls,
                        to_target,
                    });
                }
            }
        }
        scan_macro_calls(child, source, from, ctx, out);
    }
}

/// A name inside a macro's flat tokens that is handed on as a value rather than called —
/// `format!("{:?}", ids.map(format::render_row))`. The last segment of a `::` path counts
/// whatever it resolves to (the qualifier is the evidence, as with a call); a bare name
/// counts only when this file imports or declares it, since a macro's tokens are full of
/// locals. A name followed by `(` is a call (`scan_macro_calls` has it), one followed by
/// `::` or `!` is a qualifier or a macro, and one after `.` is a field or method.
pub(crate) fn macro_value_ref<'t>(
    ident: Node<'t>,
    source: &[u8],
    from: &str,
    ctx: &FileContext<'t>,
) -> Option<RefDecl> {
    let name = ident.utf8_text(source).ok()?;
    if ctx.bindings.get(name, ident.start_byte()).is_some() {
        return None;
    }
    if let Some(next) = ident.next_sibling() {
        let opens_call =
            next.kind() == "token_tree" && next.child(0).is_some_and(|c| c.kind() == "(");
        if opens_call || matches!(next.utf8_text(source), Ok("::" | "!")) {
            return None;
        }
    }
    let after_path = match ident.prev_sibling().map(|p| p.utf8_text(source)) {
        Some(Ok(".")) => return None,
        Some(Ok("::")) => true,
        _ => false,
    };
    let (to_name, to_target) = macro_ref(ident, from, source, ctx);
    if !after_path && !matches!(to_target, RefTarget::Module(_)) {
        return None;
    }
    Some(RefDecl {
        from_qualified_path: from.to_string(),
        to_name,
        kind: EdgeKind::References,
        to_target,
    })
}
