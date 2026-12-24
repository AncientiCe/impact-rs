//! Lets code inside macros be read like any other.
//!
//! The grammar gives what a macro is handed as a flat run of tokens. Most of it is ordinary
//! code: `assert!(row.scan())` reads like the call `assert (row.scan())`, and what
//! `pin_project! { struct Body { .. } }` holds are items. Only the macro's own signs are
//! replaced, byte by byte, so that every position stays what it was. Where the result doesn't
//! parse, the macro stays as it is.

use std::collections::HashSet;
use std::ops::Range;

use tree_sitter::{Node, Parser, Tree};

/// How often what doesn't parse is put back before giving up on the rest.
const MAX_ROUNDS: usize = 4;

/// Source text with macros opened.
pub(crate) struct Opened {
    pub(crate) source: String,
    pub(crate) tree: Tree,
    /// Where the arguments of each call start that is really a macro.
    macros: HashSet<usize>,
}

impl Opened {
    /// Whether this call is one of a macro.
    pub(crate) fn is_macro(&self, call: Node) -> bool {
        call.child_by_field_name("arguments")
            .is_some_and(|arguments| self.macros.contains(&arguments.start_byte()))
    }
}

/// `name!(..)` or `name![..]`: where it starts, its `!`, and its brackets with what is between.
struct Call {
    start: usize,
    bang: usize,
    given: Range<usize>,
    /// The `;` of `vec![row; 3]`.
    semicolon: Option<usize>,
}

/// Turns the macros in the code of functions into calls.
pub(crate) fn open_calls(parser: &mut Parser, source: &str, tree: &Tree) -> Opened {
    let mut calls = Vec::new();
    collect_calls(tree.root_node(), &mut calls);
    for _ in 0..MAX_ROUNDS {
        if calls.is_empty() {
            break;
        }
        let mut bytes = source.as_bytes().to_vec();
        for call in &calls {
            bytes[call.bang] = b' ';
            bytes[call.given.start] = b'(';
            bytes[call.given.end - 1] = b')';
            if let Some(at) = call.semicolon {
                bytes[at] = b',';
            }
        }
        let Some((source, tree)) = parsed(parser, bytes) else {
            break;
        };
        let failed: Vec<Range<usize>> = calls
            .iter()
            .filter(|call| !is_call(tree.root_node(), call))
            .map(|call| call.given.clone())
            .collect();
        if failed.is_empty() {
            let macros = calls.iter().map(|call| call.given.start).collect();
            return Opened {
                source,
                tree,
                macros,
            };
        }
        // What is inside one that stays closed stays closed.
        calls.retain(|call| {
            !failed
                .iter()
                .any(|f| f.start <= call.given.start && call.given.end <= f.end)
        });
    }
    Opened {
        source: source.to_string(),
        tree: tree.clone(),
        macros: HashSet::new(),
    }
}

/// Takes the macros away around structs and enums, or `None` if there are none.
pub(crate) fn open_items(parser: &mut Parser, source: &str, tree: &Tree) -> Option<(String, Tree)> {
    let mut found = Vec::new();
    collect_items(parser, source, tree.root_node(), &mut found);
    if found.is_empty() {
        return None;
    }
    let mut bytes = source.as_bytes().to_vec();
    for (head, end) in found {
        bytes[head].fill(b' ');
        bytes[end] = b' ';
    }
    parsed(parser, bytes)
}

fn parsed(parser: &mut Parser, bytes: Vec<u8>) -> Option<(String, Tree)> {
    let source = String::from_utf8(bytes).ok()?;
    let tree = parser.parse(&source, None)?;
    Some((source, tree))
}

/// Whether `call` came out as a call without an error in it.
fn is_call(root: Node, call: &Call) -> bool {
    let mut node = root.descendant_for_byte_range(call.start, call.given.end);
    while let Some(found) = node {
        if found.start_byte() != call.start || found.end_byte() != call.given.end {
            return false;
        }
        if found.kind() == "call_expression" {
            return !found.has_error()
                && found
                    .child_by_field_name("arguments")
                    .is_some_and(|a| a.byte_range() == call.given);
        }
        node = found.parent();
    }
    false
}

fn collect_calls(node: Node, out: &mut Vec<Call>) {
    let mut cursor = node.walk();
    let children: Vec<Node> = node.children(&mut cursor).collect();
    if node.kind() == "macro_invocation" && is_in_function(node) {
        if let Some(at) = children.iter().position(|c| c.kind() == "!") {
            out.extend(call(&children, at, node.start_byte()));
        }
    }
    if node.kind() == "token_tree" {
        for (at, sign) in children.iter().enumerate().skip(1) {
            if sign.kind() == "!" && children[at - 1].kind() == "identifier" {
                out.extend(call(&children, at, path_start(&children, at - 1)));
            }
        }
    }
    // The body of a macro's own definition is a pattern, not code.
    if node.kind() != "macro_definition" {
        for child in children {
            collect_calls(child, out);
        }
    }
}

/// Where the path starts that ends in the token at `last`: `log::debug`.
fn path_start(tokens: &[Node], last: usize) -> usize {
    let mut first = last;
    while first >= 2 && tokens[first - 1].kind() == "::" && tokens[first - 2].kind() == "identifier"
    {
        first -= 2;
    }
    tokens[first].start_byte()
}

/// The macro whose `!` is at `at` among `tokens`, if it can be a call.
fn call(tokens: &[Node], at: usize, start: usize) -> Option<Call> {
    let given = tokens.get(at + 1).filter(|t| t.kind() == "token_tree")?;
    let is_open = matches!(given.child(0)?.kind(), "(" | "[");
    let mut cursor = given.walk();
    let semicolon = given.children(&mut cursor).find(|t| t.kind() == ";");
    is_open.then(|| Call {
        start,
        bang: tokens[at].start_byte(),
        given: given.byte_range(),
        semicolon: semicolon.map(|t| t.start_byte()),
    })
}

fn is_in_function(node: Node) -> bool {
    let mut around = node.parent();
    while let Some(one) = around {
        match one.kind() {
            "block" => return true,
            "source_file" | "declaration_list" => return false,
            _ => around = one.parent(),
        }
    }
    false
}

/// The macros around structs and enums: what stands in front of the content, and the place of
/// the closing brace.
fn collect_items(
    parser: &mut Parser,
    source: &str,
    node: Node,
    out: &mut Vec<(Range<usize>, usize)>,
) {
    let mut cursor = node.walk();
    let children: Vec<Node> = node.children(&mut cursor).collect();
    for child in children {
        match child.kind() {
            "mod_item" | "declaration_list" | "expression_statement" => {
                collect_items(parser, source, child, out);
            }
            "macro_invocation" => {
                let count = child.child_count();
                let Some(content) = count.checked_sub(1).and_then(|at| child.child(at)) else {
                    continue;
                };
                let inside = content.start_byte() + 1..content.end_byte().saturating_sub(1);
                let is_block = content.child(0).is_some_and(|c| c.kind() == "{");
                let text = source.get(inside.clone()).filter(|_| is_block);
                let tree = text.and_then(|text| parser.parse(text, None));
                if tree.is_some_and(|tree| holds_types(tree.root_node())) {
                    out.push((child.start_byte()..inside.start, inside.end));
                }
            }
            _ => {}
        }
    }
}

/// Whether these are structs and enums, with nothing that isn't an item.
fn holds_types(root: Node) -> bool {
    let mut cursor = root.walk();
    let kinds: Vec<&str> = root.children(&mut cursor).map(|c| c.kind()).collect();
    let is_type = |kind: &&str| matches!(*kind, "struct_item" | "enum_item");
    let is_other = |kind: &&str| {
        matches!(
            *kind,
            "attribute_item" | "impl_item" | "line_comment" | "block_comment"
        )
    };
    !root.has_error()
        && kinds.iter().any(is_type)
        && kinds.iter().all(|kind| is_type(kind) || is_other(kind))
}
