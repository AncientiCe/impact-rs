//! Which module each name is from, for the code at one place of a file.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use tree_sitter::Node;

use crate::imports::{collect_use, declared_modules, UseModule};
use crate::references::prepend_module;
use crate::{field_text, join_path};

/// What a name stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Named {
    /// What a module has under a name, or one of several modules with a `|` between them.
    In(String, String),
    /// Something the function around declares.
    Local,
    /// It isn't from here.
    Outside,
}

/// A module or a block with names of its own.
struct Space {
    range: Range<usize>,
    module: String,
    is_block: bool,
    names: HashMap<String, Named>,
    /// The modules imported whole.
    globs: Vec<String>,
}

pub(crate) struct Names {
    /// An outer one is in front of those in it.
    spaces: Vec<Space>,
    crate_root: String,
}

impl Names {
    pub(crate) fn new(root: Node, source: &[u8], prefix: &str, crate_root: &str) -> Self {
        let mut names = Self {
            spaces: Vec::new(),
            crate_root: crate_root.to_string(),
        };
        names.enter(root, source, prefix, false);
        names
    }

    fn enter(&mut self, node: Node, source: &[u8], module: &str, is_block: bool) {
        let mut space = Space {
            range: node.byte_range(),
            module: module.to_string(),
            is_block,
            names: HashMap::new(),
            globs: Vec::new(),
        };
        let modules = match is_block {
            true => HashSet::new(),
            false => declared_modules(node, source),
        };
        let from = UseModule {
            prefix: module,
            crate_root: &self.crate_root,
            modules: &modules,
        };
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            match child.kind() {
                "use_declaration" => {
                    let mut imported = Vec::new();
                    if let Some(argument) = child.child_by_field_name("argument") {
                        collect_use(argument, source, &from, &[], &mut imported);
                    }
                    for name in imported {
                        if name.local == "*" {
                            space.globs.push(name.module);
                        } else {
                            let from = Named::In(name.module, name.original);
                            space.names.insert(name.local, from);
                        }
                    }
                }
                "function_item" | "struct_item" | "enum_item" | "union_item" | "trait_item"
                | "type_item" | "const_item" | "static_item" | "mod_item" => {
                    if let Some(name) = field_text(child, "name", source) {
                        let own = match is_block {
                            true => Named::Local,
                            false => Named::In(module.to_string(), name.to_string()),
                        };
                        space.names.insert(name.to_string(), own);
                    }
                }
                _ => {}
            }
        }
        if !is_block || !space.names.is_empty() || !space.globs.is_empty() {
            self.spaces.push(space);
        }
        self.enter_inner(node, source, module);
    }

    fn enter_inner(&mut self, node: Node, source: &[u8], module: &str) {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            let body = child.child_by_field_name("body");
            match (child.kind(), body, field_text(child, "name", source)) {
                ("mod_item", Some(body), Some(name)) => {
                    self.enter(body, source, &join_path(module, name), false);
                }
                ("block", _, _) => self.enter(child, source, module, true),
                _ => self.enter_inner(child, source, module),
            }
        }
    }

    fn around(&self, at: usize) -> impl Iterator<Item = &Space> {
        let spaces = self.spaces.iter().rev();
        spaces.filter(move |space| space.range.contains(&at))
    }

    /// The path of the module the code at `at` is in.
    pub(crate) fn module(&self, at: usize) -> &str {
        self.around(at).next().map_or("", |space| &space.module)
    }

    pub(crate) fn find(&self, name: &str, at: usize) -> Named {
        let mut globs = Vec::new();
        for space in self.around(at) {
            if let Some(found) = space.names.get(name) {
                return found.clone();
            }
            globs.extend(space.globs.iter().map(String::as_str));
            // A module doesn't see the names of the one around it.
            if !space.is_block {
                break;
            }
        }
        match globs.is_empty() {
            true => Named::Outside,
            false => Named::In(globs.join("|"), name.to_string()),
        }
    }

    /// The module that a path in front of a name leads to.
    pub(crate) fn module_at(&self, segments: &[String], at: usize) -> Option<String> {
        let (first, rest) = segments.split_first()?;
        let rest = rest.join("::");
        match first.as_str() {
            "crate" => Some(prepend_module(&self.crate_root, &rest)),
            "self" => Some(prepend_module(self.module(at), &rest)),
            "super" => {
                let climbs = segments.iter().take_while(|s| *s == "super").count();
                let mut parent: Vec<&str> = self.module(at).split("::").collect();
                parent.truncate(parent.len().saturating_sub(climbs));
                let rest = segments[climbs..].join("::");
                Some(prepend_module(&parent.join("::"), &rest))
            }
            _ => match self.find(first, at) {
                Named::In(module, name) => {
                    // What is imported whole can have the module, or it is another crate.
                    let is_named = self
                        .around(at)
                        .any(|space| space.names.contains_key(first.as_str()));
                    match is_named {
                        true => Some(prepend_module(&prepend_module(&module, &name), &rest)),
                        false => Some(segments.join("::")),
                    }
                }
                Named::Local => None,
                Named::Outside => Some(segments.join("::")),
            },
        }
    }
}
