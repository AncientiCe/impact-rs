//! What a file calls, uses and loads.

use std::collections::{HashMap, HashSet};

use impact_core::followed::Follow;
use impact_core::receivers::Value;
use impact_core::{Bindings, EdgeKind, FileScope, RefDecl, RefTarget, MODULE_SCOPE};
use tree_sitter::Node;

use crate::bindings::{annotated_type, constructed_type, dotted_name, enclosing_class};
use crate::routes::{
    collect_route_registration, jsx_attribute_value_identifier, jsx_tag_name_identifier,
    navigated_route_key, ROUTE_PREFIX,
};
use crate::scopes::{property_name, From};
use crate::symbols::{
    anonymous_default_function, contains_array, contains_call, exports_assigned_function,
    function_field_name, is_proxy_trap, last_identifier_text, test_block, DEFAULT_EXPORT,
};
use crate::values::{whole, Reader};
use crate::{field_text, is_class, join_path};

/// What one file says about the names used in it.
pub(crate) struct FileContext<'t> {
    pub(crate) scope: FileScope,
    /// Says what expressions are made of.
    pub(crate) reader: Reader<'t>,
    /// Names bound by `import * as ns`: `ns.foo()` calls the module's own `foo`.
    pub(crate) namespaces: HashSet<String>,
    /// What each parameter and local variable holds.
    pub(crate) bindings: Bindings,
    /// The declared type of each class field.
    pub(crate) fields: HashMap<String, String>,
}

impl std::ops::Deref for FileContext<'_> {
    type Target = FileScope;

    fn deref(&self) -> &FileScope {
        &self.scope
    }
}

impl<'t> FileContext<'t> {
    /// Whether a parameter or local variable of an enclosing function hides whatever this
    /// file imports or declares under `identifier`'s name.
    pub(crate) fn is_shadowed(&self, identifier: Node, name: &str) -> bool {
        let bound = self.reader.scopes.value(name, identifier.start_byte());
        bound.is_some_and(|(_, is_top)| !is_top)
    }

    /// The use of `name` on what `object` is, or `untyped` if nothing can be said about that.
    pub(crate) fn follow(
        &self,
        object: Node<'t>,
        name: &str,
        is_called: bool,
        untyped: (String, RefTarget),
        is_builtin: bool,
    ) -> (String, RefTarget) {
        let of = self.reader.value(object);
        if let Some(module) = whole(&of) {
            return (format!("::{name}"), RefTarget::Module(module.to_string()));
        }
        let (to_name, target) = untyped;
        let is_guess = matches!(
            target,
            RefTarget::Opaque | RefTarget::Builtin | RefTarget::Property
        );
        let otherwise = (!(is_guess && is_builtin)).then_some(target);
        let at = object.start_byte();
        match self.member_of(of, name, is_called, otherwise.clone(), at) {
            Some(followed) => (to_name, followed),
            None => (to_name, otherwise.unwrap_or(RefTarget::Builtin)),
        }
    }

    /// The member `name` of `of`, unless nothing is known about that.
    pub(crate) fn member_of(
        &self,
        of: Value,
        name: &str,
        is_called: bool,
        otherwise: Option<RefTarget>,
        at: usize,
    ) -> Option<RefTarget> {
        (of != Value::Unknown).then(|| {
            RefTarget::Follow(Box::new(Follow {
                module: self.scope.module().to_string(),
                types: self.reader.scopes.types_around(at),
                of,
                member: name.to_string(),
                is_called,
                otherwise: otherwise.map(Box::new),
            }))
        })
    }

    /// Reads the member `name` of `of`, if anything is known about that.
    pub(crate) fn push_read(
        &self,
        of: Value,
        name: &str,
        at: Node,
        from: &str,
        out: &mut Vec<RefDecl>,
    ) {
        if let Some(target) = self.member_of(of, name, false, None, at.start_byte()) {
            out.push(RefDecl {
                from_qualified_path: from.to_string(),
                to_name: name.to_string(),
                kind: EdgeKind::References,
                to_target: target,
            });
        }
    }

    /// `{ cart: .. }` says what the `cart` of whatever has to be there is.
    pub(crate) fn push_made(
        &self,
        key: Option<Node<'t>>,
        part: Node<'t>,
        from: &str,
        out: &mut Vec<RefDecl>,
    ) {
        let name = key.and_then(|k| property_name(k, self.reader.source));
        if let (Some(name), Some(object)) = (name, part.parent()) {
            self.push_read(self.reader.wanted(object), name, part, from, out);
        }
    }

    /// What a bare call of something calls that a function or block around has declared.
    pub(crate) fn local_callee(&self, callee: Node<'t>, name: &str) -> Option<(String, RefTarget)> {
        let scopes = &self.reader.scopes;
        if let Some((of, member)) = self.reader.taken_from(callee) {
            let target = self.member_of(of, member, true, None, callee.start_byte())?;
            return Some((member.to_string(), target));
        }
        let (binding, _) = scopes.value(name, callee.start_byte())?;
        let declaration = match binding.from {
            From::Function(node) | From::Variable(node) => node,
            _ => return None,
        };
        scopes.path(declaration)?;
        let module = RefTarget::Module(self.scope.module().to_string());
        Some((format!("::{name}"), module))
    }

    /// Where an identifier used as a value points: `Opaque` for a local.
    pub(crate) fn value_target(&self, identifier: Node, name: &str) -> RefTarget {
        if self.is_shadowed(identifier, name) {
            RefTarget::Opaque
        } else {
            self.scope.bare(name)
        }
    }
}

/// Methods of the built-in types nearly every file uses: arrays, strings, maps, promises,
/// and the web platform's headers, bodies and event targets.
pub(crate) const BUILTIN_METHODS: &[&str] = &[
    "abort",
    "addEventListener",
    "all",
    "append",
    "arrayBuffer",
    "at",
    "blob",
    "catch",
    "charAt",
    "charCodeAt",
    "clear",
    "clone",
    "close",
    "concat",
    "delete",
    "dispatchEvent",
    "endsWith",
    "entries",
    "every",
    "exec",
    "fill",
    "filter",
    "finally",
    "find",
    "findIndex",
    "flat",
    "flatMap",
    "forEach",
    "formData",
    "from",
    "get",
    "getReader",
    "getTime",
    "getWriter",
    "has",
    "hasOwnProperty",
    "includes",
    "indexOf",
    "join",
    "json",
    "keys",
    "lastIndexOf",
    "map",
    "match",
    "matchAll",
    "next",
    "of",
    "padEnd",
    "padStart",
    "pop",
    "push",
    "read",
    "reduce",
    "reject",
    "removeEventListener",
    "repeat",
    "replace",
    "replaceAll",
    "resolve",
    "reverse",
    "set",
    "shift",
    "slice",
    "some",
    "sort",
    "splice",
    "split",
    "startsWith",
    "substring",
    "subarray",
    "test",
    "text",
    "then",
    "toFixed",
    "toISOString",
    "toLowerCase",
    "toString",
    "toUpperCase",
    "trim",
    "trimEnd",
    "trimStart",
    "unshift",
    "values",
    "write",
];

/// The name and target of a callee this file can say something about, or `None` for one
/// with no name (a curried call).
pub(crate) fn callee_ref<'t>(
    callee: Node<'t>,
    source: &[u8],
    scope: &FileContext<'t>,
) -> Option<(String, RefTarget)> {
    match callee.kind() {
        "identifier" => {
            let name = callee.utf8_text(source).ok()?;
            if scope.is_shadowed(callee, name) {
                return scope.local_callee(callee, name);
            }
            // Only a bare callee can be a local alias of an import; in `ns.print()` the
            // name is a member of whatever `ns` is, which no alias of ours renames.
            let original = scope.original_name(name);
            Some(match scope.bare(name) {
                RefTarget::Module(module) => (format!("::{original}"), RefTarget::Module(module)),
                target => (original.to_string(), target),
            })
        }
        "member_expression" => member_ref(callee, true, source, scope),
        _ => last_identifier_text(callee, source).map(|n| (n.to_string(), RefTarget::Opaque)),
    }
}

/// The name and target of `object.name`, called or read.
///
/// The receivers that carry evidence are `this` and `super`, an imported or declared name,
/// and anything whose class this file states: a parameter, a variable, a field of `this`.
/// Any other receiver leaves only the name.
pub(crate) fn member_ref<'t>(
    member: Node<'t>,
    is_call: bool,
    source: &[u8],
    scope: &FileContext<'t>,
) -> Option<(String, RefTarget)> {
    let name = field_text(member, "property", source)?;
    let object = member.child_by_field_name("object")?;
    let untyped = || {
        let target = match is_call {
            false => RefTarget::Property,
            true if BUILTIN_METHODS.contains(&name) => RefTarget::Builtin,
            true => RefTarget::Opaque,
        };
        (name.to_string(), target)
    };
    let found = match object.kind() {
        "this" => match enclosing_class(member).and_then(|c| field_text(c, "name", source)) {
            Some(class) => Some((format!("{class}::{name}"), scope.own())),
            None => Some((name.to_string(), scope.own())),
        },
        "super" => enclosing_class(member)
            .and_then(|class| base_classes(class, source, scope).into_iter().next())
            .map(|(base, target)| (format!("{base}::{name}"), target)),
        "identifier" => {
            let receiver = object.utf8_text(source).ok()?;
            match scope.bindings.get(receiver, object.start_byte()) {
                Some(Some(declared)) => typed_member_ref(declared, name, scope),
                Some(None) => None,
                None => match scope.qualified(receiver) {
                    RefTarget::Module(module) if scope.namespaces.contains(receiver) => {
                        Some((format!("::{name}"), RefTarget::Module(module)))
                    }
                    // What a built-in's method name is called on here is most likely just
                    // a value; the receiver has a reference of its own.
                    RefTarget::Module(module) if BUILTIN_METHODS.contains(&name) => {
                        Some((name.to_string(), RefTarget::Module(module)))
                    }
                    RefTarget::Module(module) => {
                        let original = scope.original_name(receiver);
                        Some((format!("{original}::{name}"), RefTarget::Module(module)))
                    }
                    _ => None,
                },
            }
        }
        // `this.service.run()`.
        "member_expression" => object
            .child_by_field_name("object")
            .filter(|o| o.kind() == "this")
            .and_then(|_| field_text(object, "property", source))
            .and_then(|field| scope.fields.get(field))
            .and_then(|declared| typed_member_ref(declared, name, scope)),
        "new_expression" => constructed_type(object, source)
            .and_then(|declared| typed_member_ref(&declared, name, scope)),
        _ => None,
    };
    let is_builtin = is_builtin_member_call(member, source);
    let untyped = found.unwrap_or_else(untyped);
    Some(scope.follow(object, name, is_call, untyped, is_builtin))
}

/// The name and target of the class or interface `declared` (`Context`, `core::Schema`),
/// when this file imports or declares it.
pub(crate) fn type_ref(declared: &str, scope: &FileContext) -> Option<(String, RefTarget)> {
    if let Some((namespace, rest)) = declared.split_once("::") {
        return match scope.qualified(namespace) {
            target @ RefTarget::Module(_) => Some((rest.to_string(), target)),
            _ => None,
        };
    }
    match scope.bare(declared) {
        target @ (RefTarget::Module(_) | RefTarget::ModuleDefault(_)) => {
            Some((scope.original_name(declared).to_string(), target))
        }
        _ => None,
    }
}

/// `name` as a member of the class `declared`.
pub(crate) fn typed_member_ref(
    declared: &str,
    name: &str,
    scope: &FileContext,
) -> Option<(String, RefTarget)> {
    let (class, target) = type_ref(declared, scope)?;
    let target = match target {
        // The linker finds a default export by its mark, not by name; a member needs the
        // module.
        RefTarget::ModuleDefault(module) => RefTarget::Module(module),
        target => target,
    };
    Some((format!("{class}::{name}"), target))
}

/// Every class and interface a class or interface declaration extends or implements.
pub(crate) fn base_classes(
    declaration: Node,
    source: &[u8],
    scope: &FileContext,
) -> Vec<(String, RefTarget)> {
    fn collect(node: Node, source: &[u8], scope: &FileContext, out: &mut Vec<(String, RefTarget)>) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "class_heritage"
                | "extends_clause"
                | "implements_clause"
                | "extends_type_clause" => collect(child, source, scope, out),
                "generic_type" => out
                    .extend(annotated_type(child, source).and_then(|name| type_ref(&name, scope))),
                "identifier"
                | "member_expression"
                | "type_identifier"
                | "nested_type_identifier"
                    if node != child && node.kind().contains("clause") =>
                {
                    out.extend(dotted_name(child, source).and_then(|name| type_ref(&name, scope)))
                }
                // Plain JavaScript has no `extends_clause`: the base is right there.
                "identifier" if node.kind() == "class_heritage" => {
                    out.extend(dotted_name(child, source).and_then(|name| type_ref(&name, scope)))
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    collect(declaration, source, scope, &mut out);
    out
}

/// The receiver of a member call whose object is a plain identifier: `store` in
/// `store.get()`. `None` for `this.method()`, a chained receiver (`a.b.c()`, `f().g()`)
/// or a bare call.
pub(crate) fn member_call_receiver<'a>(callee: Node, source: &'a [u8]) -> Option<&'a str> {
    if callee.kind() != "member_expression" {
        return None;
    }
    callee
        .child_by_field_name("object")
        .filter(|object| object.kind() == "identifier")
        .and_then(|object| object.utf8_text(source).ok())
}

/// `Function.prototype`'s own invokers. `fn.apply(...)` runs `fn`, never a project
/// function called `apply`.
pub(crate) const FUNCTION_PROTOTYPE_INVOKERS: &[&str] = &["apply", "call", "bind"];

/// JavaScript's built-in global objects. `Date.now()`, `Reflect.ownKeys(...)` or
/// `Object.keys(...)` on one that this file neither imports nor declares is the
/// runtime's, not a project function — or a `const now = Date.now()` indexed somewhere —
/// that happens to share the member's name.
pub(crate) const BUILTIN_NAMESPACES: &[&str] = &[
    "Reflect",
    "Object",
    "Math",
    "JSON",
    "Promise",
    "Array",
    "Number",
    "String",
    "Symbol",
    "Atomics",
    "Intl",
    "console",
    "Date",
    "BigInt",
    "Boolean",
    "Error",
    "RegExp",
    "Map",
    "Set",
    "WeakMap",
    "WeakSet",
    "ArrayBuffer",
    "DataView",
    "Proxy",
];

/// Whether a member-call callee is a JavaScript builtin by its shape alone: an invoker
/// from `Function.prototype` or a member of a built-in namespace. Only meaningful for a
/// callee `call_target` left `Opaque` — a receiver this file imports or declares (a local
/// `Reflect`, `this.apply()`) has evidence of its own and keeps its edge.
pub(crate) fn is_builtin_member_call(callee: Node, source: &[u8]) -> bool {
    if callee.kind() != "member_expression" {
        return false;
    }
    let property = callee
        .child_by_field_name("property")
        .and_then(|p| p.utf8_text(source).ok());
    if property.is_some_and(|p| FUNCTION_PROTOTYPE_INVOKERS.contains(&p)) {
        return true;
    }
    callee
        .child_by_field_name("object")
        .filter(|object| object.kind() == "identifier")
        .and_then(|object| object.utf8_text(source).ok())
        .is_some_and(|object| BUILTIN_NAMESPACES.contains(&object))
}

/// One `call_expression`'s references — the call itself, calls hidden in its callee and
/// arguments, and bare identifiers handed to it as arguments — for `collect_refs`.
// Same parameters as `collect_refs`, which it's split out of and recurses back into.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_call<'t>(
    call: Node<'t>,
    source: &[u8],
    prefix: &str,
    current_fn: Option<&str>,
    is_test_file: bool,
    scope: &FileContext<'t>,
    out: &mut Vec<RefDecl>,
) {
    // Outside every function body, the call runs when the file loads: its caller is the
    // file's module scope. (`prefix` is still the file's own module here — only a test
    // block changes it, and that sets `current_fn`.)
    let module_scope = join_path(prefix, MODULE_SCOPE);
    let from = current_fn.unwrap_or(&module_scope);
    if let Some(key) = navigated_route_key(call, source) {
        out.push(RefDecl {
            from_qualified_path: from.to_string(),
            to_name: format!("{ROUTE_PREFIX}{key}"),
            kind: EdgeKind::References,
            to_target: RefTarget::Opaque,
        });
    }
    // A curried call (`withTheme(name, getStyles)(Button)`) calls whatever the inner call
    // returns, which has no name: the last identifier inside that callee is one of the
    // inner call's arguments. The inner call is recorded by the recursion below.
    if let Some(func) = call
        .child_by_field_name("function")
        .filter(|func| func.kind() != "call_expression")
    {
        if let Some((to_name, to_target)) = callee_ref(func, source, scope) {
            let is_untyped = matches!(to_target, RefTarget::Opaque | RefTarget::Builtin);
            if !(is_untyped && is_builtin_member_call(func, source)) {
                out.push(RefDecl {
                    from_qualified_path: from.to_string(),
                    to_name,
                    kind: EdgeKind::Calls,
                    to_target,
                });
            }
        }
        // `store.get()` on an imported object constant calls one of its properties, and
        // only `store` itself is an indexed symbol — the `get` above finds nothing in
        // `store`'s module. The receiver binding is the dependency, so it gets a
        // reference of its own, exactly as passing `store` as a value would.
        if let Some(receiver) = member_call_receiver(func, source) {
            let to_target = if scope.is_shadowed(func, receiver) {
                RefTarget::Opaque
            } else {
                scope.bare(receiver)
            };
            if !matches!(to_target, RefTarget::Opaque) {
                out.push(RefDecl {
                    from_qualified_path: from.to_string(),
                    to_name: scope.original_name(receiver).to_string(),
                    kind: EdgeKind::References,
                    to_target,
                });
            }
        }
    }
    // A chained call puts its receiver in the callee, not the arguments:
    // `expect(value).toEqual(x)` and `getUser().save()` both hide a whole call in there,
    // and descending only into arguments dropped it.
    if let Some(callee) = call.child_by_field_name("function") {
        // A curried callee is itself a call, and `collect_refs` only walks a node's
        // children — handed the inner call, it would never see that call itself.
        if callee.kind() == "call_expression" {
            collect_call(callee, source, prefix, current_fn, is_test_file, scope, out);
        } else {
            collect_refs(callee, source, prefix, current_fn, is_test_file, scope, out);
        }
    }
    if let Some(args) = call.child_by_field_name("arguments") {
        collect_arguments(args, source, prefix, current_fn, is_test_file, scope, out);
    }
}

/// What the arguments of a call or a construction refer to, for `collect_refs`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_arguments<'t>(
    args: Node<'t>,
    source: &[u8],
    prefix: &str,
    current_fn: Option<&str>,
    is_test_file: bool,
    scope: &FileContext<'t>,
    out: &mut Vec<RefDecl>,
) {
    // A bare identifier handed as a call argument (`testRunner(theFunction)`,
    // a saga-testing library's entry point invoking its argument internally)
    // is a value reference, not a call — the call target extraction above
    // only ever sees `testRunner`, never `theFunction`. Same shape and same
    // `References` edge kind as the jsx_attribute/pair/shorthand cases below,
    // just for a plain positional argument instead of a prop or object value.
    if let Some(from) = current_fn {
        let mut inner = args.walk();
        for argument in args.children(&mut inner) {
            if argument.kind() != "identifier" {
                continue;
            }
            if let Ok(name) = argument.utf8_text(source) {
                let to_target = scope.value_target(argument, name);
                if !matches!(to_target, RefTarget::Opaque) {
                    out.push(RefDecl {
                        from_qualified_path: from.to_string(),
                        to_name: scope.original_name(name).to_string(),
                        kind: EdgeKind::References,
                        to_target,
                    });
                }
            }
        }
    }
    collect_refs(args, source, prefix, current_fn, is_test_file, scope, out);
}

/// Walks the same declaration shapes as `walk`, but descends into function/method bodies
/// (which `walk` deliberately doesn't) to find `call_expression`s, recording each as a
/// `RefDecl` from the enclosing function. `current_fn` is `None` outside any function
/// body, matching `impact-lang-rust`'s `collect_refs`; a call there is attributed to the
/// file's module scope instead (see `collect_call`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_refs<'t>(
    node: Node<'t>,
    source: &[u8],
    prefix: &str,
    current_fn: Option<&str>,
    is_test_file: bool,
    scope: &FileContext<'t>,
    out: &mut Vec<RefDecl>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            // A trap has no symbol of its own (see `is_proxy_trap`): what it calls, the
            // function that built the proxy calls, since every use of the proxy runs it.
            "method_definition" if is_proxy_trap(child, source) => {
                if let Some(body) = child.child_by_field_name("body") {
                    collect_refs(body, source, prefix, current_fn, is_test_file, scope, out);
                }
            }
            "function_declaration" | "generator_function_declaration" | "method_definition" => {
                if let Some(name) = field_text(child, "name", source) {
                    let qualified = join_path(prefix, name);
                    for part in ["parameters", "return_type", "body"] {
                        if let Some(part) = child.child_by_field_name(part) {
                            collect_refs(
                                part,
                                source,
                                prefix,
                                Some(&qualified),
                                is_test_file,
                                scope,
                                out,
                            );
                        }
                    }
                }
            }
            "expression_statement" => {
                if let Some((name, function)) = exports_assigned_function(child, source) {
                    let qualified = join_path(prefix, name);
                    collect_refs(
                        function,
                        source,
                        prefix,
                        Some(&qualified),
                        is_test_file,
                        scope,
                        out,
                    );
                } else {
                    collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
                }
            }
            // `export default () => { ... }` — the calls inside belong to the `default`
            // symbol `push_anonymous_default_export` registered, not to the module scope.
            "export_statement" if anonymous_default_function(child).is_some() => {
                if let Some(function) = anonymous_default_function(child) {
                    let qualified = join_path(prefix, DEFAULT_EXPORT);
                    collect_refs(
                        function,
                        source,
                        prefix,
                        Some(&qualified),
                        is_test_file,
                        scope,
                        out,
                    );
                }
            }
            "lexical_declaration" | "variable_declaration" => {
                collect_refs_fn_valued_declarators(
                    child,
                    source,
                    prefix,
                    current_fn,
                    is_test_file,
                    scope,
                    out,
                );
            }
            "call_expression" if is_test_file && test_block(child, source).is_some() => {
                // Safe to unwrap the option we just matched on; kept as a `let` so the
                // borrow of `child` lives long enough for the recursive walk.
                if let Some((title, body)) = test_block(child, source) {
                    let qualified = join_path(prefix, &title);
                    collect_refs(
                        body,
                        source,
                        &join_path(prefix, &title),
                        Some(&qualified),
                        is_test_file,
                        scope,
                        out,
                    );
                }
            }
            "call_expression" => {
                collect_call(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            // A bare identifier as an array element (`const sagas = [fooSaga, barSaga]`) —
            // the registry shape a redux-saga-style `array.map(fn => spawn(fn))` root saga
            // uses. The array itself carries the real references; the `.map` callback's
            // parameter is just a local rebinding of whichever element is being iterated,
            // so nothing further is needed once the array's own elements are captured here.
            "array" => {
                if let Some(from) = current_fn {
                    let mut inner = child.walk();
                    for element in child.children(&mut inner) {
                        if element.kind() != "identifier" {
                            continue;
                        }
                        if let Ok(name) = element.utf8_text(source) {
                            let to_target = scope.value_target(element, name);
                            if !matches!(to_target, RefTarget::Opaque) {
                                out.push(RefDecl {
                                    from_qualified_path: from.to_string(),
                                    to_name: scope.original_name(name).to_string(),
                                    kind: EdgeKind::References,
                                    to_target,
                                });
                            }
                        }
                    }
                }
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            "public_field_definition" | "field_definition"
                if function_field_name(child, source).is_some() =>
            {
                if let Some(name) = function_field_name(child, source) {
                    let qualified = join_path(prefix, name);
                    let from = Some(qualified.as_str());
                    collect_refs(child, source, prefix, from, is_test_file, scope, out);
                }
            }
            "new_expression" => {
                let module_scope = join_path(scope.module(), MODULE_SCOPE);
                let class = child
                    .child_by_field_name("constructor")
                    .and_then(|c| dotted_name(c, source))
                    .filter(|name| !scope.is_shadowed(child, name))
                    .and_then(|name| type_ref(&name, scope));
                if let Some((class, target)) = class {
                    let module = match &target {
                        RefTarget::ModuleDefault(module) => RefTarget::Module(module.clone()),
                        target => target.clone(),
                    };
                    for (to_name, to_target) in
                        [(format!("{class}::constructor"), module), (class, target)]
                    {
                        out.push(RefDecl {
                            from_qualified_path: current_fn.unwrap_or(&module_scope).to_string(),
                            to_name,
                            kind: EdgeKind::Calls,
                            to_target,
                        });
                    }
                }
                if let Some(args) = child.child_by_field_name("arguments") {
                    collect_arguments(args, source, prefix, current_fn, is_test_file, scope, out);
                }
            }
            // A property read. A call's own callee never gets here (see `collect_call`).
            "member_expression" => {
                let module_scope = join_path(scope.module(), MODULE_SCOPE);
                if let Some((to_name, to_target)) =
                    member_ref(child, false, source, scope).filter(|(_, target)| {
                        matches!(target, RefTarget::Follow(_))
                            || !is_builtin_member_call(child, source)
                    })
                {
                    out.push(RefDecl {
                        from_qualified_path: current_fn.unwrap_or(&module_scope).to_string(),
                        to_name,
                        kind: EdgeKind::References,
                        to_target,
                    });
                }
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            // A class or interface named in a signature, an annotation or a cast.
            "type_identifier" | "nested_type_identifier" => {
                let owner = current_fn
                    .map(str::to_string)
                    .or_else(|| enclosing_type_path(child, source, scope));
                let target = dotted_name(child, source).and_then(|name| type_ref(&name, scope));
                if let (Some(from), Some((to_name, to_target))) = (owner, target) {
                    out.push(RefDecl {
                        from_qualified_path: from,
                        to_name,
                        kind: EdgeKind::References,
                        to_target,
                    });
                }
            }
            "subscript_expression" => {
                let module_scope = join_path(scope.module(), MODULE_SCOPE);
                let index = child.child_by_field_name("index");
                let name = index.filter(|i| i.kind() == "string");
                let name = name.and_then(|i| property_name(i, scope.reader.source));
                if let (Some(object), Some(name)) = (child.child_by_field_name("object"), name) {
                    let of = scope.reader.value(object);
                    let from = current_fn.unwrap_or(&module_scope);
                    scope.push_read(of, name, child, from, out);
                }
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            // `const { cart } = shop`
            "shorthand_property_identifier_pattern" | "pair_pattern" => {
                let module_scope = join_path(scope.module(), MODULE_SCOPE);
                let bound = match child.child_by_field_name("value") {
                    Some(value) if value.kind() == "assignment_pattern" => {
                        value.child_by_field_name("left")
                    }
                    Some(value) => Some(value),
                    None => Some(child),
                };
                let taken = bound.filter(|b| !scope.reader.is_import(*b));
                if let Some((of, name)) = taken.and_then(|b| scope.reader.taken_from(b)) {
                    let from = current_fn.unwrap_or(&module_scope);
                    scope.push_read(of, name, child, from, out);
                }
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            "interface_declaration" => {
                push_base_refs(child, source, prefix, scope, out);
                if let Some(body) = child.child_by_field_name("body") {
                    collect_refs(body, source, prefix, current_fn, is_test_file, scope, out);
                }
            }
            "class_declaration" | "abstract_class_declaration" => {
                push_base_refs(child, source, prefix, scope, out);
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, name);
                    collect_refs(
                        body,
                        source,
                        &new_prefix,
                        current_fn,
                        is_test_file,
                        scope,
                        out,
                    );
                }
            }
            // A bare identifier handed somewhere as *data* rather than called — a JSX
            // attribute's expression value (`component={Foo}`, the shape a React
            // Navigation-style route registry uses) or an object-literal property's value
            // (`{ screen: Foo }`) — is a real dependency edge `call_expression`-only
            // extraction always missed. Emitted as `References` (already used by
            // impact-lang-rust's enum-variant references, already unioned into
            // blast-radius traversal), resolved through the same `scope` a call-target
            // identifier would be, so it gets the same confidence tiering.
            //
            // Only emitted when `scope.bare` finds real evidence (an import or a same-file
            // top-level declaration) — unlike a call target, which falls back to a
            // project-wide short-name match when `Opaque` (see `linker::resolve_ref`) and
            // accepts the false-positive risk as the cost of not missing a real call, a
            // value reference has no such excuse to fall back on: React's own callback-prop
            // convention (`onDone`, `onSave`, `onSuccess`, ...) means a *local* parameter
            // forwarded as a JSX attribute value collides with an unrelated same-named
            // symbol elsewhere in the project constantly, and `Opaque` here means exactly
            // that — no import, no local declaration, nothing tying this name to any
            // particular target at all.
            "jsx_attribute" => {
                if let Some(from) = current_fn {
                    if let Some(name) = child.named_child(0) {
                        let of = scope.reader.properties(child);
                        scope.push_read(of, scope.reader.text(name), child, from, out);
                    }
                    if let Some(identifier) = jsx_attribute_value_identifier(child) {
                        if let Ok(name) = identifier.utf8_text(source) {
                            let to_target = scope.value_target(identifier, name);
                            if !matches!(to_target, RefTarget::Opaque) {
                                out.push(RefDecl {
                                    from_qualified_path: from.to_string(),
                                    to_name: scope.original_name(name).to_string(),
                                    kind: EdgeKind::References,
                                    to_target,
                                });
                            }
                        }
                    }
                }
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            // A JSX tag name itself (`<Screen>`, `<Screen.Scrollable>`) — the single most
            // common way a React/React Native component is actually consumed, and,
            // distinctly from every other data-position case above, never a call, an
            // attribute value, or an object-literal value at all. `jsx_attribute`'s own
            // handling only ever sees a value passed *into* a tag (`component={Foo}`), not
            // the tag itself, so a component only ever rendered as `<Foo>` produced no
            // edge before this arm existed.
            "jsx_opening_element" | "jsx_self_closing_element" => {
                if let Some(from) = current_fn {
                    if let Some(identifier) = child
                        .child_by_field_name("name")
                        .and_then(jsx_tag_name_identifier)
                    {
                        if let Ok(name) = identifier.utf8_text(source) {
                            let to_target = scope.value_target(identifier, name);
                            if !matches!(to_target, RefTarget::Opaque) {
                                out.push(RefDecl {
                                    from_qualified_path: from.to_string(),
                                    to_name: scope.original_name(name).to_string(),
                                    kind: EdgeKind::References,
                                    to_target,
                                });
                            }
                        }
                    }
                }
                if !is_test_file {
                    collect_route_registration(child, source, prefix, scope, out);
                }
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            "pair" => {
                if !is_test_file {
                    collect_route_registration(child, source, prefix, scope, out);
                }
                if let Some(from) = current_fn {
                    let key = child.child_by_field_name("key");
                    scope.push_made(key, child, from, out);
                    if let Some(value) = child.child_by_field_name("value") {
                        if value.kind() == "identifier" {
                            if let Ok(name) = value.utf8_text(source) {
                                let to_target = scope.value_target(value, name);
                                if !matches!(to_target, RefTarget::Opaque) {
                                    out.push(RefDecl {
                                        from_qualified_path: from.to_string(),
                                        to_name: scope.original_name(name).to_string(),
                                        kind: EdgeKind::References,
                                        to_target,
                                    });
                                }
                            }
                        }
                    }
                }
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            // `{ ...defaultOptions, detachPreviousScreen: true }` — the object being spread
            // is read, not called, and is how a navigator overrides one option of a shared
            // set. Only a bare identifier is a reference; `...getOptions()` is a call that
            // `collect_refs` already finds by recursing.
            "spread_element" => {
                if let Some(from) = current_fn {
                    if let Some(spread) = child.named_child(0) {
                        if spread.kind() == "identifier" {
                            if let Ok(name) = spread.utf8_text(source) {
                                let to_target = scope.value_target(spread, name);
                                if !matches!(to_target, RefTarget::Opaque) {
                                    out.push(RefDecl {
                                        from_qualified_path: from.to_string(),
                                        to_name: scope.original_name(name).to_string(),
                                        kind: EdgeKind::References,
                                        to_target,
                                    });
                                }
                            }
                        }
                    }
                }
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            // A name used as a value anywhere else: `retry = withBackoff`, `cond ? a : b`,
            // `fn === noop`. Only one this file imports or declares counts.
            "identifier" => {
                if let (Some(from), Ok(name)) = (current_fn, child.utf8_text(source)) {
                    let to_target = scope.value_target(child, name);
                    if !is_binding_position(child) && !matches!(to_target, RefTarget::Opaque) {
                        out.push(RefDecl {
                            from_qualified_path: from.to_string(),
                            to_name: scope.original_name(name).to_string(),
                            kind: EdgeKind::References,
                            to_target,
                        });
                    }
                }
            }
            // A leaf node (`{ Foo }`, shorthand for `{ Foo: Foo }`) — no children to
            // recurse into.
            "shorthand_property_identifier" => {
                if let Some(from) = current_fn {
                    scope.push_made(Some(child), child, from, out);
                    if let Ok(name) = child.utf8_text(source) {
                        let to_target = scope.value_target(child, name);
                        if !matches!(to_target, RefTarget::Opaque) {
                            out.push(RefDecl {
                                from_qualified_path: from.to_string(),
                                to_name: scope.original_name(name).to_string(),
                                kind: EdgeKind::References,
                                to_target,
                            });
                        }
                    }
                }
            }
            _ => {
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
        }
    }
}

/// Whether an identifier names what is being bound, or a callee or tag `collect_refs`
/// records on its own, rather than a value being used.
pub(crate) fn is_binding_position(identifier: Node) -> bool {
    identifier.parent().is_some_and(|parent| {
        let field = match parent.kind() {
            "variable_declarator"
            | "function_declaration"
            | "function_expression"
            | "generator_function"
            | "generator_function_declaration"
            | "enum_declaration"
            | "namespace_import"
            | "internal_module" => "name",
            "required_parameter" | "optional_parameter" => "pattern",
            "arrow_function" => "parameter",
            "for_in_statement" | "assignment_pattern" => "left",
            "catch_clause" => "parameter",
            "call_expression" => "function",
            "new_expression" => "constructor",
            "formal_parameters" | "array_pattern" | "object_pattern" | "rest_pattern"
            | "import_specifier" | "export_specifier" | "import_clause" => return true,
            "pair_pattern" => "value",
            _ => return false,
        };
        parent.child_by_field_name(field) == Some(identifier)
    })
}

/// An `Extends` reference from a class or interface to everything it extends or implements.
pub(crate) fn push_base_refs(
    declaration: Node,
    source: &[u8],
    prefix: &str,
    scope: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    let Some(name) = field_text(declaration, "name", source) else {
        return;
    };
    for (to_name, to_target) in base_classes(declaration, source, scope) {
        out.push(RefDecl {
            from_qualified_path: join_path(prefix, name),
            to_name,
            kind: EdgeKind::Extends,
            to_target,
        });
    }
}

/// The qualified path of the class or interface a field's or member's annotation stands in.
pub(crate) fn enclosing_type_path(
    node: Node,
    source: &[u8],
    scope: &FileContext,
) -> Option<String> {
    let mut at = node.parent();
    while let Some(ancestor) = at {
        if is_class(ancestor) || ancestor.kind() == "interface_declaration" {
            let name = field_text(ancestor, "name", source)?;
            return Some(join_path(scope.module(), name));
        }
        at = ancestor.parent();
    }
    None
}

/// The `collect_refs` counterpart to `push_fn_valued_declarators`: for each
/// `variable_declarator` in a `const`/`let`/`var` declaration whose value is an
/// `arrow_function` or `function_expression`, recurse into that function with `current_fn`
/// switched to the declarator's name — mirroring the `function_declaration` arm above.
/// Recursing from the function node itself (not just its `body` field) matters for a
/// concise/expression-bodied arrow function like `() => helper()`: there, tree-sitter puts
/// the call expression directly in the `body` field rather than inside a
/// `statement_block`, so descending from the function node lets the normal per-child
/// dispatch below (the `call_expression` arm) match it either way. Any other declarator
/// (not function-valued, e.g. `const data = fetchData();`) isn't a new function scope, so
/// it recurses with `current_fn` unchanged — same as today's default fallthrough.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_refs_fn_valued_declarators<'t>(
    decl: Node<'t>,
    source: &[u8],
    prefix: &str,
    current_fn: Option<&str>,
    is_test_file: bool,
    scope: &FileContext<'t>,
    out: &mut Vec<RefDecl>,
) {
    let mut cursor = decl.walk();
    for declarator in decl.children(&mut cursor) {
        if declarator.kind() != "variable_declarator" {
            continue;
        }
        let fn_value = declarator.child_by_field_name("value").filter(|v| {
            matches!(
                v.kind(),
                "arrow_function" | "function_expression" | "generator_function"
            )
        });
        match (field_text(declarator, "name", source), fn_value) {
            (Some(name), Some(value)) => {
                let qualified = join_path(prefix, name);
                collect_refs(
                    value,
                    source,
                    prefix,
                    Some(&qualified),
                    is_test_file,
                    scope,
                    out,
                );
            }
            // Not a function, but its initializer may still run a call, or be (or
            // contain) an array literal — a saga/event-handler registry
            // (`const sagas = [fooSaga, barSaga]`) is the same "value, not a call" shape
            // as the JSX-attribute/object-literal cases below, just inside an array. At
            // the top level (`current_fn` is `None`) the binding is the only thing either
            // can be attributed to. Inside a function the enclosing function is the
            // better answer, so nothing changes there.
            (Some(name), None)
                if current_fn.is_none()
                    && (contains_call(declarator) || contains_array(declarator)) =>
            {
                let qualified = join_path(prefix, name);
                collect_refs(
                    declarator,
                    source,
                    prefix,
                    Some(&qualified),
                    is_test_file,
                    scope,
                    out,
                );
            }
            _ => collect_refs(
                declarator,
                source,
                prefix,
                current_fn,
                is_test_file,
                scope,
                out,
            ),
        }
    }
}
