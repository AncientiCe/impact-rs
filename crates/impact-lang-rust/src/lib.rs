use std::collections::{HashMap, HashSet};
use std::path::Path;

use impact_core::{
    Bindings, ContractRef, DetectorConfig, FileAst, LanguageAdapter, PackageDecl, RefDecl,
    SymbolDecl,
};
use tree_sitter::Node;

use crate::contracts::{collect_contracts, collect_free_fns, ContractScope};
use crate::imports::{build_scope, module_reexports};
use crate::manifest::parse_cargo_manifest;
use crate::methods::Methods;
use crate::references::{
    collect_bindings, collect_field_types, collect_impl_methods, collect_refs, scan_macro_calls,
    FileContext,
};
use crate::symbols::{push_method, walk};

mod contracts;
mod imports;
mod manifest;
mod methods;
mod references;
mod symbols;

pub struct RustAdapter {
    config: DetectorConfig,
}

impl RustAdapter {
    pub fn new(config: DetectorConfig) -> Self {
        Self { config }
    }

    fn language() -> tree_sitter::Language {
        tree_sitter_rust::LANGUAGE.into()
    }
}

impl Default for RustAdapter {
    fn default() -> Self {
        Self::new(DetectorConfig::default())
    }
}

impl LanguageAdapter for RustAdapter {
    fn language_id(&self) -> &'static str {
        "rust"
    }

    fn file_globs(&self) -> &[&str] {
        &["**/*.rs"]
    }

    fn manifest_globs(&self) -> &[&str] {
        &["**/Cargo.toml"]
    }

    fn parse_manifest(&self, path: &Path, source: &str) -> Option<PackageDecl> {
        parse_cargo_manifest(&path.to_string_lossy().replace('\\', "/"), source)
    }

    fn parse_file(&self, path: &Path, source: &str) -> anyhow::Result<FileAst> {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&Self::language())?;
        let tree = parser
            .parse(source, None)
            .ok_or_else(|| anyhow::anyhow!("tree-sitter failed to parse {}", path.display()))?;
        Ok(FileAst {
            path: path.to_string_lossy().replace('\\', "/"),
            source: source.to_string(),
            tree,
        })
    }

    fn extract_symbols(&self, ast: &FileAst) -> Vec<SymbolDecl> {
        let prefix = module_prefix(&ast.path);
        let source = ast.source.as_bytes();
        let methods = Methods::collect(ast.tree.root_node(), source, &prefix);
        let mut out = Vec::new();
        walk(
            ast.tree.root_node(),
            source,
            &prefix,
            &self.config,
            &methods,
            &mut out,
        );
        for method in &methods.all {
            if method.body.is_some() {
                push_method(&mut out, method, methods.path(method), false);
            }
        }
        out
    }

    fn extract_references(&self, ast: &FileAst) -> Vec<RefDecl> {
        let prefix = module_prefix(&ast.path);
        let crate_root = crate_root(&ast.path);
        let source = ast.source.as_bytes();
        let scope = build_scope(ast.tree.root_node(), source, &prefix, &crate_root);
        let field_types = collect_field_types(ast.tree.root_node(), source);
        let mut bindings = Bindings::default();
        let mut value_types = Bindings::default();
        let root = ast.tree.root_node();
        collect_bindings(
            root,
            source,
            &root.byte_range(),
            &mut bindings,
            &mut value_types,
        );
        let methods = Methods::collect(root, source, &prefix);
        let mut impl_methods = HashMap::new();
        collect_impl_methods(root, source, &prefix, &methods, &mut impl_methods);
        let mut out = module_reexports(root, source, &prefix, &crate_root);
        let ctx = FileContext {
            scope,
            crate_root,
            field_types,
            bindings,
            value_types,
            methods,
            impl_methods,
        };
        collect_refs(root, source, &prefix, None, &ctx, &mut out);
        for method in &ctx.methods.all {
            if let Some(body) = method.body {
                scan_macro_calls(body, source, ctx.methods.path(method), &ctx, &mut out);
            }
        }
        out
    }

    fn extract_contract_refs(&self, ast: &FileAst) -> Vec<ContractRef> {
        let prefix = module_prefix(&ast.path);
        let source = ast.source.as_bytes();
        let methods = Methods::collect(ast.tree.root_node(), source, &prefix);
        let mut free_fns = HashSet::new();
        collect_free_fns(ast.tree.root_node(), source, &prefix, &mut free_fns);
        let mut out = Vec::new();
        collect_contracts(
            ast.tree.root_node(),
            source,
            &prefix,
            None,
            &ContractScope {
                config: &self.config,
                free_fns: &free_fns,
                methods: &methods,
            },
            &mut out,
        );
        out
    }
}

/// Derives a Rust module path from a file path relative to the crate root, e.g.
/// `src/payment/service.rs` -> `payment::service`, `src/lib.rs` -> `` (crate root).
/// Approximate: doesn't follow `#[path = "..."]` or `mod` declarations that diverge from
/// the filesystem layout — good enough for the structural blast-radius this tool computes,
/// not a claim of full module-resolution correctness.
fn module_prefix(rel_path: &str) -> String {
    let path = rel_path.replace('\\', "/");
    let path = path.strip_prefix("src/").unwrap_or(&path);
    let path = path.strip_suffix(".rs").unwrap_or(path);
    let mut segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if matches!(segments.last(), Some(&"lib") | Some(&"main") | Some(&"mod")) {
        segments.pop();
    }
    segments.join("::")
}

/// The module path `crate::` means in a file: the crate root its `src/` directory is
/// indexed under (`apps::gateway::src` for `apps/gateway/src/bridge.rs`, `` for a
/// top-level `src/`). A file outside any `src/` — an integration test, an example, or a
/// binary whose manifest puts it somewhere else (`crates/core/main.rs`) — doesn't say where
/// its crate starts, so `crate` stays as written for the linker to place.
fn crate_root(rel_path: &str) -> String {
    let path = rel_path.replace('\\', "/");
    if path.starts_with("src/") {
        return String::new();
    }
    match path.rfind("/src/") {
        Some(end) => path[..end + "/src".len()].replace('/', "::"),
        None => "crate".to_string(),
    }
}

fn join_path(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}::{name}")
    }
}

fn field_text<'a>(node: Node, field: &str, source: &'a [u8]) -> Option<&'a str> {
    node.child_by_field_name(field)?.utf8_text(source).ok()
}
