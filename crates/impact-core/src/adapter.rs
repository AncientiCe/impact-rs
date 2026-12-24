use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::followed::Follow;
use crate::graph::{ContractKind, EdgeKind, MethodShape, NodeKind};
use crate::receivers::{Fact, Says, Value, Written};
use crate::typed::{ExpressionId, FileDeclarations};
use crate::visible::{Place, Use};

/// A parsed source file: the tree-sitter tree plus what produced it. `impact-core`
/// depends on the generic `tree-sitter` crate (parsing infrastructure, language-agnostic)
/// but never on a specific grammar crate like `tree-sitter-rust` — that dependency lives
/// only in the adapter crate for that language.
pub struct FileAst {
    pub path: String,
    pub source: String,
    pub tree: tree_sitter::Tree,
}

/// The last segment of a file's module-scope symbol: `boot::<module>` is the code in
/// `boot`'s file that runs when the file is loaded, outside any function body — a bare
/// `init();` statement, say. An adapter that emits one declares it as a
/// `NodeKind::Module` symbol, attributes top-level calls to it, and emits an
/// `EdgeKind::Imports` reference from each importing file's own module scope to it, so
/// every file whose loading runs that code is reachable as a dependent of it.
///
/// A barrel that re-exports names from another module (`export { a } from`, `export *
/// from`) additionally emits an `Imports` reference from its own module scope whose
/// `to_name` is that name (`*` for all of them), which is how the linker follows an import
/// of the barrel through to the symbol (see `Reexports` in `linker`).
///
/// Angle brackets because no language this project reads allows them in an identifier:
/// no call site's name can ever resolve here by accident.
pub const MODULE_SCOPE: &str = "<module>";

/// The module a dependency that isn't part of the project is put under. Nothing is indexed
/// there.
pub const EXTERNAL: &str = "<external>";

/// Put in front of an import's full path (`<import>::example.com::shop::store`) by an adapter
/// for a language that imports by one, so that the linker can tell from the manifests which
/// directory it is, or that it isn't the project's (see `RefTarget::Module`).
pub const IMPORTED: &str = "<import>";

/// A symbol found in one file, before it's turned into a graph `Node`. The indexer
/// (not the adapter) computes the symbol's stable `NodeId`, so adapters don't need to
/// know about project identity.
#[derive(Debug, Clone)]
pub struct SymbolDecl {
    pub kind: NodeKind,
    pub qualified_path: String,
    pub line: usize,
    /// The last line of this symbol's own span (1-indexed, inclusive) — its closing
    /// brace/`end` for a block-bodied declaration, or the same as `line` for a
    /// single-line one. Lets `compute_diff_impact` map a touched line to the symbol that
    /// actually contains it instead of only the nearest preceding declaration.
    pub end_line: usize,
    pub is_test: bool,
    /// Whether this symbol was declared in a file the adapter recognized as
    /// tool-generated (Go's standard `// Code generated ... DO NOT EDIT.` marker, so
    /// far — see `impact-lang-go`). Never a guess: an adapter that can't structurally
    /// tell always leaves this `false`. Drives `Resolver::in_module` preferring a
    /// non-generated candidate when a package-scoped call resolves to more than one
    /// same-named method — a generated mock living beside its real implementation
    /// shouldn't be what silently downgrades that implementation's own confidence.
    pub is_generated: bool,
    /// Whether this symbol is the module's default export (TypeScript/JavaScript's
    /// `export default <name>`). Never a guess: an adapter with no such concept (every
    /// adapter but `impact-lang-ts`, so far) always leaves this `false`. Drives
    /// `Resolver::in_module_default`, which lets a default import resolve regardless of
    /// what local alias the importing file gives it — unlike a named import, a default
    /// import's binding name carries no information about the target's own declared
    /// name, so matching by name (`Resolver::in_module`) is structurally the wrong tool
    /// for it.
    pub is_default_export: bool,
    /// Whether this symbol only declares a signature, with no body of its own — a Go
    /// interface's method spec, so far (see `impact-lang-go`). Never a guess: an adapter
    /// that doesn't index such declarations always leaves this `false`. Drives
    /// `Resolver::in_module` preferring a concrete candidate: a package-scoped call
    /// matching both an interface's spec and the method that implements it shouldn't
    /// cost the implementation its own confidence. A call the adapter could tie to the
    /// interface itself reaches the spec through its own, type-scoped reference.
    pub is_abstract: bool,
    /// A method's signature, for linking an interface's method specs to the
    /// methods satisfying them (see `MethodShape`). Filled in by an adapter whose
    /// language satisfies interfaces structurally — Go, so far — for interface specs
    /// (`is_abstract`) and concrete methods alike. Rust fills it in for every function of
    /// an `impl`, whose path may then end in `[..]` telling it from others of the same path
    /// (`Body::from[From<String>]`), and gives a `signature` to those of a generic trait: the
    /// type of the one parameter that tells them apart. Swift and C++ fill it in for every
    /// function and property, with its type and what it takes. `None` everywhere else.
    pub method: Option<MethodShape>,
}

/// How far an adapter could narrow down what a reference's `to_name` actually refers to,
/// using only what's visible in the one file it parsed. The linker needs this because a
/// bare name on its own is very weak evidence: `prune()` matching exactly one `prune` in
/// the project does *not* mean the call goes there, and reporting that match as `Exact`
/// is worse than reporting nothing — it looks authoritative while being wrong.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RefTarget {
    /// The adapter resolved the name to a module: an import/`use` brought it in, it's
    /// declared in this same file, or it's visible from the same package. The string is a
    /// `::`-joined segment path; the linker matches symbols whose own qualified path
    /// contains those segments (see `Resolver::in_module`), which is what lets a
    /// directory-scoped language (Go, Kotlin) and a file-scoped one (TypeScript, Rust)
    /// share one rule.
    ///
    /// A last segment of `*` (`store::*`) means any file right in the directory in front of
    /// it, and no deeper. The reference's `to_name` is then an expression (see
    /// `Directories`).
    Module(String),
    /// The adapter resolved the name to a *default* import: the module a default
    /// import/`export ... from` bound the name to, where — unlike `Module` — the name at
    /// the call site is only ever the importer's own chosen alias, never evidence of what
    /// the target itself is called. The linker matches this against whichever symbol in
    /// that module is marked `SymbolDecl::is_default_export` (see
    /// `Resolver::in_module_default`) instead of matching by name.
    ModuleDefault(String),
    /// The adapter looked for scope evidence and found none: a method call on a receiver
    /// whose type it can't determine, or a bare name with no matching import and no
    /// same-file declaration. Still resolved structurally — over-reporting beats missing
    /// a caller — but never as `Exact`.
    Opaque,
    /// Like `Opaque`, for a method call whose name a built-in type also has (`get`, `map`,
    /// `items`). With the receiver's type unknown the call is more likely the built-in's
    /// than the project's, however unique the name is in the project, so it never
    /// resolves above `Heuristic`.
    Builtin,
    /// A member *read* (`order.price`, not called) off a receiver whose type the adapter
    /// can't tell. It can only be a property or getter, so it resolves to nothing but a
    /// type's `NodeKind::Field` members, and never as `Exact`.
    Member,
    /// The same, in a language where any object can have any property: `res.status` in
    /// TypeScript is as likely a plain object's as the one class's that declares a
    /// `status` getter. Never above `Confidence::Heuristic`.
    Property,
    /// Expression number so and so of the file's `FileDeclarations`, for a language whose
    /// adapter leaves following types to the linker (see `typed`). The reference's `to_name`
    /// is only the last name in it.
    Expression(ExpressionId),
    /// Everything a file declares. Not a use of anything: its reference is an
    /// `EdgeKind::HasType` one, and there is one for each file.
    Declarations(Box<FileDeclarations>),
    /// Nothing in the file could narrow this name in the first place, so structural resolution
    /// is the best evidence available rather than a guess, and `Exact` stays on the table.
    Unscoped,
    /// A use in a language without imports of single names, where a type's members can be
    /// declared in any file (see `visible`). The reference's `to_name` is a bare name.
    Visible(Use),
    /// A use of a member whose type the linker follows, in a language with imports (see
    /// `followed`).
    Follow(Box<Follow>),
    /// What a declaration says about types, for such a language (see `receivers`). Not a use
    /// of anything: its reference is an `EdgeKind::HasType` one, with the declared name.
    Fact(Box<Fact>),
}

impl RefTarget {
    /// The same without the expressions and types in it, for those nested too deeply to be
    /// kept: a call at the end of a hundred others. It is then a use of something unknown.
    pub(crate) fn without_expressions(&self) -> Self {
        match self {
            RefTarget::Follow(used) => RefTarget::Follow(Box::new(Follow {
                of: Value::Unknown,
                ..(**used).clone()
            })),
            RefTarget::Visible(used) => {
                let place = match &used.place {
                    Place::On {
                        is_builtin: true, ..
                    } => Place::Builtin,
                    Place::On { .. } => Place::Unknown,
                    place => place.clone(),
                };
                RefTarget::Visible(Use {
                    place,
                    handed: None,
                    ..used.clone()
                })
            }
            RefTarget::Fact(fact) => RefTarget::Fact(Box::new(Fact {
                says: match &fact.says {
                    Says::Gives(..) | Says::Holds(_) => Says::Holds(Value::Unknown),
                    _ => Says::Means(Written::Unknown),
                },
                ..(**fact).clone()
            })),
            other => other.clone(),
        }
    }
}

/// A reference found in one file, before the linker resolves it into a graph `Edge`.
/// `from_qualified_path` is the containing symbol (e.g. the function a call site is in);
/// `to_name` is the adapter's best-effort name for the target — a bare identifier, not
/// necessarily a full qualified path, since resolving it properly against the *project*
/// is the linker's job. Two spellings say more than the bare name does. `Type::member` is a
/// member of a type the adapter could name, which the linker also looks for on the types
/// that one extends. A leading `::` (`::render`) is a call that can't be a method, because
/// nothing but a module stands in front of it, so a free function wins over a same-named
/// method. After either, the type of a call's one argument can follow in parentheses
/// (`Body::from(&str)`), for a language where it decides between functions of one name.
/// `to_target` is what the adapter could work out about the name
/// from its own file: which module an import binds it to, or that it couldn't tell.
#[derive(Debug, Clone)]
pub struct RefDecl {
    pub from_qualified_path: String,
    pub to_name: String,
    pub kind: EdgeKind,
    pub to_target: RefTarget,
}

/// Which side of a contract relationship a symbol is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContractRole {
    Produces,
    Consumes,
    Reads,
    Writes,
}

/// A symbol's relationship to a contract (an API route, an event type, a database
/// table), before the linker resolves both ends into a graph `Edge`.
///
/// `symbol_name` is resolved the same way `RefDecl.to_name` is (exact qualified-path
/// match first, short-name fallback), so an adapter can pass either a fully-resolved
/// qualified path (e.g. the function it's currently inside, already known exactly) or a
/// bare name it can't resolve itself (e.g. an axum route's handler, referenced only by
/// name at the registration site) — the linker doesn't need to know which.
///
/// `contract_id` is always resolved as an exact match against a `Contract` node's
/// qualified path — never short-name fallback, since contract identities (`"POST
/// /payments"`, `"PaymentCreated"`, `"payments"`) are deliberately bare, project-wide-
/// unique strings, not scoped names that could collide with something unrelated.
#[derive(Debug, Clone)]
pub struct ContractRef {
    pub contract_kind: ContractKind,
    pub contract_id: String,
    pub symbol_name: String,
    pub role: ContractRole,
}

/// One package (a Cargo crate, so far) whose manifest an adapter read: where it lives,
/// what its own code calls it, and which other packages it may use.
///
/// The linker uses this for two things a single source file can't tell it. It rewrites
/// an import of a dependency (`use wire_protocol::X`, which only says `wire_protocol`)
/// to the path that package's symbols are indexed under (`crates::wire-protocol::src`).
/// And it keeps a reference from resolving into a package its own package doesn't depend
/// on: code can only call what its package can see, however unique a name is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageDecl {
    /// The directory holding the manifest, relative to the project root and
    /// `/`-separated; `""` for a manifest at the root itself. Every file under it (and
    /// not under a nested package's own root) belongs to this package.
    pub root: String,
    /// The package's own name, as other manifests list it in their dependencies.
    pub name: String,
    /// The name the package's other targets use for its library (`wire_protocol` for a
    /// package named `wire-protocol`) — its binary and tests import it like any
    /// dependency.
    pub import_name: String,
    /// The qualified-path prefix the package's library symbols are indexed under — what
    /// an import of `import_name` means in this project's own symbol paths.
    pub module_root: String,
    /// The directory holding the package's shipped code (a crate's `src/`). Files outside
    /// it — tests, benches, examples — may use its dev-only dependencies.
    pub source_root: String,
    pub dependencies: Vec<PackageDependency>,
}

/// One entry in a package's dependency list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageDependency {
    /// The depended-on package's name (its `PackageDecl::name`).
    pub package: String,
    /// The name the depending package's code uses for it — usually the package name in
    /// the language's own spelling, but a manifest can rename a dependency.
    pub import_name: String,
    /// Whether only the package's test code may use it (a Cargo dev-dependency).
    pub dev_only: bool,
}

/// One language's plug-in to the indexer. Implementations own everything specific to
/// their language (grammar, symbol shapes); the core graph, cache, and query engine
/// never depend on a specific language.
pub trait LanguageAdapter: Send + Sync {
    fn language_id(&self) -> &'static str;

    /// Glob patterns (relative to a project root) this adapter claims, e.g. `**/*.rs`.
    fn file_globs(&self) -> &[&str];

    /// Glob patterns for package manifests this adapter can read (`**/Cargo.toml`). Each
    /// match is handed to `parse_manifest` on every index run. Empty by default: a
    /// language without packages this adapter understands gets no package boundaries.
    fn manifest_globs(&self) -> &[&str] {
        &[]
    }

    /// The package a manifest declares, or `None` for one that declares none (a Cargo
    /// workspace root with no `[package]`, or a manifest that doesn't parse).
    fn parse_manifest(&self, _path: &Path, _source: &str) -> Option<PackageDecl> {
        None
    }

    fn parse_file(&self, path: &Path, source: &str) -> anyhow::Result<FileAst>;

    fn extract_symbols(&self, ast: &FileAst) -> Vec<SymbolDecl>;

    fn extract_references(&self, ast: &FileAst) -> Vec<RefDecl>;

    /// API/event/database contract relationships found in this file. Framework-specific
    /// (which macros, which route-registration shape) and driven by whatever detector
    /// configuration the adapter was constructed with.
    fn extract_contract_refs(&self, ast: &FileAst) -> Vec<ContractRef>;
}
