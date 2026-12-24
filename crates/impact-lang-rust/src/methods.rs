//! The functions of a file's `impl` blocks, and the types that tell them apart.

use std::collections::{HashMap, HashSet};

use impact_core::Bindings;
use tree_sitter::Node;

use crate::references::{expression_type_name, starts_uppercase, STD_TYPES};
use crate::{field_text, join_path};

/// An `impl` block's type name without its generic parameter list: `Container` for both
/// `impl Container` and `impl<T> Container<T>` (a `generic_type` node whose own `type`
/// field is the plain name) — the qualified path should identify the type, not restate
/// its generics at every impl site.
pub(crate) fn impl_type_name<'a>(impl_item: Node, source: &'a [u8]) -> Option<&'a str> {
    let type_node = impl_item.child_by_field_name("type")?;
    if type_node.kind() == "generic_type" {
        type_node
            .child_by_field_name("type")?
            .utf8_text(source)
            .ok()
    } else {
        type_node.utf8_text(source).ok()
    }
}

/// A function in an `impl` block.
pub(crate) struct Method<'t> {
    /// The path its type and name give it, which other functions here may share.
    pub(crate) base: String,
    /// What tells it from those: the trait it implements (`From<String>`), the type as the
    /// `impl` writes it (`Wrapper<u8>`), or the macro the `impl` is written in (`from_impl!`).
    pub(crate) label: String,
    pub(crate) type_name: &'t str,
    /// The type of its one parameter, when the trait it implements has type arguments and
    /// so can be implemented once for each.
    pub(crate) parameter: Option<String>,
    pub(crate) node: Node<'t>,
    pub(crate) end_line: usize,
    /// The tokens of its body, for one inside a macro.
    pub(crate) body: Option<Node<'t>>,
}

/// The functions of a file's `impl` blocks, by where each one starts.
///
/// Rust lets one type have many functions of one name, each from another trait
/// (`Display::fmt`, `Debug::fmt`) or another version of the same one (`From<String>`,
/// `From<&str>`). Those get their label added to their path, as `Body::from[From<String>]`.
pub(crate) struct Methods<'t> {
    pub(crate) all: Vec<Method<'t>>,
    pub(crate) by_start: HashMap<usize, usize>,
    pub(crate) paths: Vec<String>,
}

impl<'t> Methods<'t> {
    pub(crate) fn collect(root: Node<'t>, source: &'t [u8], prefix: &str) -> Self {
        let mut all = Vec::new();
        collect_methods(root, source, prefix, &mut all);
        let mut labels: HashMap<&str, HashSet<&str>> = HashMap::new();
        for method in &all {
            labels
                .entry(&method.base)
                .or_default()
                .insert(&method.label);
        }
        let paths = all
            .iter()
            .map(|m| {
                let alone = labels.get(m.base.as_str()).is_none_or(|l| l.len() == 1);
                if alone {
                    m.base.clone()
                } else {
                    format!("{}[{}]", m.base, m.label)
                }
            })
            .collect();
        let by_start = all
            .iter()
            .enumerate()
            .map(|(i, m)| (m.node.start_byte(), i))
            .collect();
        Self {
            all,
            by_start,
            paths,
        }
    }

    pub(crate) fn at(&self, function: Node) -> Option<&Method<'t>> {
        self.all.get(*self.by_start.get(&function.start_byte())?)
    }

    pub(crate) fn path<'a>(&'a self, method: &'a Method) -> &'a str {
        self.by_start
            .get(&method.node.start_byte())
            .and_then(|i| self.paths.get(*i))
            .unwrap_or(&method.base)
    }

    /// The path of `function`, which is `name` under `prefix` unless it is one of these.
    pub(crate) fn path_of(&self, function: Node, prefix: &str, name: &str) -> String {
        match self.at(function) {
            Some(method) => self.path(method).to_string(),
            None => join_path(prefix, name),
        }
    }
}

pub(crate) fn collect_methods<'t>(
    node: Node<'t>,
    source: &'t [u8],
    prefix: &str,
    out: &mut Vec<Method<'t>>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "impl_item" => collect_impl(child, source, prefix, out),
            "mod_item" => {
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    collect_methods(body, source, &join_path(prefix, name), out);
                }
            }
            "macro_definition" => {
                if let Some(name) = field_text(child, "name", source) {
                    collect_macro_impls(child, source, prefix, name, out);
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn collect_impl<'t>(
    item: Node<'t>,
    source: &'t [u8],
    prefix: &str,
    out: &mut Vec<Method<'t>>,
) {
    let (Some(type_name), Some(type_node), Some(body)) = (
        impl_type_name(item, source),
        item.child_by_field_name("type"),
        item.child_by_field_name("body"),
    ) else {
        return;
    };
    let implemented = item.child_by_field_name("trait");
    let label = implemented.unwrap_or(type_node).utf8_text(source);
    let label = normalized_type(label.unwrap_or(type_name));
    let has_versions = implemented.is_some_and(|t| t.kind() == "generic_type");
    let mut cursor = body.walk();
    for function in body.children(&mut cursor) {
        if function.kind() != "function_item" {
            continue;
        }
        let Some(name) = field_text(function, "name", source) else {
            continue;
        };
        let parameter = function
            .child_by_field_name("parameters")
            .filter(|parameters| has_versions && parameters.named_child_count() == 1)
            .and_then(|parameters| parameters.named_child(0)?.child_by_field_name("type"))
            .and_then(|declared| concrete_type(declared, source));
        out.push(Method {
            base: join_path(&join_path(prefix, type_name), name),
            label: label.clone(),
            type_name,
            parameter,
            node: function,
            end_line: function.end_position().row + 1,
            body: None,
        });
    }
}

/// Finds the `impl` blocks a `macro_rules!` holds for a type it names outright
/// (`impl From<$ty> for Body { .. }`). A macro's body is flat tokens rather than items, so
/// they are read off those: `impl`, the last `for` before the block, a type, the block.
pub(crate) fn collect_macro_impls<'t>(
    node: Node<'t>,
    source: &'t [u8],
    prefix: &str,
    macro_name: &str,
    out: &mut Vec<Method<'t>>,
) {
    let mut cursor = node.walk();
    let tokens: Vec<Node<'t>> = node.children(&mut cursor).collect();
    let text = |at: usize| tokens.get(at).and_then(|t| t.utf8_text(source).ok());
    for (at, token) in tokens.iter().enumerate() {
        collect_macro_impls(*token, source, prefix, macro_name, out);
        if token.kind() != "impl" {
            continue;
        }
        let Some(block) = (at..tokens.len()).find(|i| is_block(tokens[*i])) else {
            continue;
        };
        // `for<'a> Fn(&'a str)` is a bound, not what the `impl` is for.
        let Some(mut named) = (at..block)
            .rev()
            .find(|i| tokens[*i].kind() == "for" && text(i + 1) != Some("<"))
            .map(|i| i + 1)
        else {
            continue;
        };
        while text(named + 1) == Some("::") {
            named += 2;
        }
        let Some(type_name) = text(named).filter(|_| tokens[named].kind() == "identifier") else {
            continue;
        };
        collect_macro_methods(tokens[block], source, |name, node, body| Method {
            base: join_path(&join_path(prefix, type_name), name),
            label: format!("{macro_name}!"),
            type_name,
            parameter: None,
            node,
            end_line: body.end_position().row + 1,
            body: Some(body),
        })
        .into_iter()
        .for_each(|method| out.push(method));
    }
}

/// Each `fn name(..) { .. }` among the tokens of an `impl` block, from its `fn` to its body.
pub(crate) fn collect_macro_methods<'t>(
    block: Node<'t>,
    source: &'t [u8],
    method: impl Fn(&'t str, Node<'t>, Node<'t>) -> Method<'t>,
) -> Vec<Method<'t>> {
    let mut cursor = block.walk();
    let tokens: Vec<Node<'t>> = block.children(&mut cursor).collect();
    let starts = (0..tokens.len()).filter(|i| tokens[*i].kind() == "fn");
    starts
        .filter_map(|at| {
            let name = tokens.get(at + 1).filter(|t| t.kind() == "identifier")?;
            let body = tokens[at..].iter().find(|t| is_block(**t))?;
            Some(method(name.utf8_text(source).ok()?, tokens[at], *body))
        })
        .collect()
}

/// Whether a macro token is a `{ .. }` group.
pub(crate) fn is_block(token: Node) -> bool {
    token.kind() == "token_tree" && token.child(0).is_some_and(|c| c.kind() == "{")
}

/// A type as written, without what two spellings of it can differ in: spaces, lifetimes and
/// the path in front of a name. `&'static str` is `&str`, `std::borrow::Cow<'a, str>` is
/// `Cow<str>`. Holds no space and no `::`, so it can stand inside a symbol's path.
pub(crate) fn normalized_type(text: &str) -> String {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        if is_word(first) {
            let end = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
            // `dyn Error`
            if out.ends_with(is_word) {
                out.push('_');
            }
            out.push_str(&rest[..end]);
            rest = &rest[end..];
        } else if first == '\'' {
            rest = rest[1..].trim_start_matches(is_word);
        } else if let Some(after) = rest.strip_prefix("::") {
            out.truncate(out.trim_end_matches(is_word).len());
            rest = after;
        } else {
            if !(first == ',' && out.ends_with('<')) {
                out.push(first);
            }
            rest = &rest[first.len_utf8()..];
        }
        rest = rest.trim_start();
    }
    out.replace("<>", "")
}

/// `normalized_type` of a type that names one: not `impl Trait`, `Self`, or a generic
/// parameter of the function or `impl` around it.
pub(crate) fn concrete_type(declared: Node, source: &[u8]) -> Option<String> {
    let text = normalized_type(declared.utf8_text(source).ok()?);
    let words: HashSet<&str> = text
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .collect();
    if ["Self", "impl", "_", "$"].iter().any(|w| words.contains(w)) || text.contains("impl_") {
        return None;
    }
    let mut around = declared.parent();
    while let Some(node) = around {
        if let Some(parameters) = node.child_by_field_name("type_parameters") {
            let mut cursor = parameters.walk();
            let is_generic = parameters
                .named_children(&mut cursor)
                .filter_map(|p| field_text(p, "name", source))
                .any(|name| words.contains(name));
            if is_generic {
                return None;
            }
        }
        around = node.parent();
    }
    Some(text)
}

/// The type of a value handed to a call, when the code states it: a literal, a constructed
/// value, or a local whose own type is known (`locals`).
pub(crate) fn argument_type(value: Node, source: &[u8], locals: &Bindings) -> Option<String> {
    match value.kind() {
        "string_literal" | "raw_string_literal" => {
            let is_bytes = value.utf8_text(source).ok()?.starts_with('b');
            (!is_bytes).then(|| "&str".to_string())
        }
        "unit_expression" => Some("()".to_string()),
        "macro_invocation" => {
            (field_text(value, "macro", source)? == "format").then(|| "String".to_string())
        }
        "reference_expression" => {
            let of = argument_type(value.child_by_field_name("value")?, source, locals)?;
            Some(format!("&{of}"))
        }
        "identifier" => {
            let name = value.utf8_text(source).ok()?;
            locals.get(name, value.start_byte())??.to_string().into()
        }
        "call_expression" => {
            let function = value.child_by_field_name("function")?;
            let arguments = value.child_by_field_name("arguments")?;
            let is_apart = function.end_byte() < arguments.start_byte();
            let name = match function.kind() {
                "field_expression" => {
                    let method = field_text(function, "field", source)?;
                    return (method == "to_string").then(|| "String".to_string());
                }
                // `format!(..)`, once opened (see `opened`).
                "identifier" if is_apart && function.utf8_text(source) == Ok("format") => {
                    return Some("String".to_string());
                }
                // `Cents(5)`
                "identifier" => function.utf8_text(source).ok()?,
                _ => expression_type_name(value, source)?,
            };
            stated_type(name)
        }
        "struct_expression" => stated_type(expression_type_name(value, source)?),
        _ => None,
    }
}

/// A type known only by the name in front of a construction. The standard library's are
/// mostly generic (`Vec::new()`) or built into something else (`Some(5)`, `Path::new`).
pub(crate) fn stated_type(name: &str) -> Option<String> {
    let is_plain = name == "String" || !STD_TYPES.contains(&name);
    (is_plain && starts_uppercase(name) && name != "Self").then(|| name.to_string())
}
