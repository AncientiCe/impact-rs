use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// What tells a function from others of its name: for matching a method with an interface's
/// method spec (see `Directories::implementations`), or a call with the overload it runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MethodShape {
    /// The parameter and result types, in a form two methods agree on exactly when their
    /// signatures match. `None` when the adapter can't state it — for an interface's spec,
    /// that keeps the whole interface out of satisfaction matching, since a type matching
    /// only part of an interface's method set isn't an implementation of it.
    pub signature: Option<String>,
    /// The type it is a member of, for a language whose types can have members declared in
    /// any file. That type may turn out to be a namespace (`void shop::open() {}` in C++).
    pub owner: Option<String>,
    /// What it takes, for a language where the arguments' number and labels decide between
    /// functions of one name.
    pub takes: Option<Vec<ParameterShape>>,
    /// Whether it is a type declared elsewhere that this only adds to or makes a special case
    /// of: `extension Cart` in Swift, `struct Writer<int>` in C++.
    pub is_partial: bool,
    /// Whether only its own file can use it: `private` in Swift, `static` outside a class in
    /// C++.
    pub is_local: bool,
    pub mode: Mode,
}

/// What a function says about how it can be called, besides what it takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Plain,
    /// Swift's `async`.
    Async,
    /// C++'s `const`, `&`, `const &` and `&&` behind the parameters.
    Const,
    Lvalue,
    ConstLvalue,
    Rvalue,
}

/// How a call is made, as far as that can decide between functions taking the same.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Manner {
    #[default]
    Unknown,
    /// With Swift's `await`, or in a language that has it, without.
    Awaited,
    Unawaited,
    /// On something C++ code can't change, that it can, or that is about to go away.
    Constant,
    Changeable,
    Temporary,
}

impl Manner {
    /// The modes that suit it, the best first.
    pub(crate) fn wanted(self) -> &'static [Mode] {
        match self {
            Manner::Unknown => &[],
            Manner::Awaited => &[Mode::Async, Mode::Plain],
            Manner::Unawaited => &[Mode::Plain, Mode::Async],
            Manner::Constant => &[Mode::ConstLvalue, Mode::Const],
            Manner::Changeable => &[Mode::Lvalue, Mode::Plain, Mode::ConstLvalue, Mode::Const],
            Manner::Temporary => &[Mode::Rvalue, Mode::Plain, Mode::ConstLvalue, Mode::Const],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ParameterShape {
    /// What a call has to name the argument, `_` for nothing.
    pub label: String,
    /// Whether a call can leave it out. `None` when only another declaration of the same
    /// function says so.
    pub is_optional: Option<bool>,
    pub is_variadic: bool,
    /// Whether its type says that it is a function.
    pub is_function: bool,
    /// Whether that function is asynchronous.
    pub is_async: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ContractKind {
    ApiRoute,
    Event,
    Table,
    Test,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NodeKind {
    Module,
    Type,
    Function,
    /// An enum's variant, or a property or variable that runs code.
    Field,
    /// A field, property or enum case that only holds a value. Only what is known to use it
    /// leads to it: a name alone never does.
    Value,
    Trait,
    Contract(ContractKind),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NodeId(pub String);

impl NodeId {
    /// Stable id derived from where a symbol lives, not where it's stored — the same
    /// symbol re-indexed from an unchanged file always gets the same id.
    pub fn new(project_id: &str, qualified_path: &str, kind: NodeKind) -> Self {
        let seed = format!("{project_id}\u{0}{qualified_path}\u{0}{kind:?}");
        NodeId(blake3::hash(seed.as_bytes()).to_hex().to_string())
    }
}

impl std::fmt::Display for NodeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub kind: NodeKind,
    pub qualified_path: String,
    pub file: String,
    pub line: usize,
    /// 1-indexed, inclusive last line of this symbol's own span — see
    /// `SymbolDecl::end_line`. `0` for a `Contract` node the indexer synthesizes (no real
    /// declaration site of its own), matching `line`'s existing `0` for that case.
    pub end_line: usize,
    pub language: String,
    /// Whether this `Function` node is a test (`#[test]`, `#[tokio::test]`, ...), or this
    /// `Module` node is a test file's module scope (see `MODULE_SCOPE`). Always `false`
    /// for other kinds. Drives the TESTS section of a blast-radius report.
    pub is_test: bool,
    /// See `SymbolDecl::is_generated` — carried through unchanged onto the graph node so
    /// `Resolver::in_module` can read it without a second lookup.
    pub is_generated: bool,
    /// See `SymbolDecl::is_default_export` — carried through unchanged onto the graph
    /// node so `Resolver::in_module_default` can read it without a second lookup.
    pub is_default_export: bool,
    /// See `SymbolDecl::is_abstract` — carried through unchanged onto the graph node so
    /// `Resolver::in_module` can read it without a second lookup.
    pub is_abstract: bool,
    /// See `SymbolDecl::method` — carried through unchanged onto the graph node so
    /// `Directories` can read it without a second lookup.
    pub method: Option<MethodShape>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EdgeKind {
    Calls,
    References,
    /// A class to the class or interface it extends. A dependency like `References`, and
    /// what the linker follows to find a method the class inherits instead of declaring.
    Extends,
    /// What a function returns, a variable or field holds, or a type is made of. Only tells
    /// the linker where a call on it goes (see `Directories`); never an edge of the graph.
    HasType,
    Implements,
    Contains,
    Imports,
    Produces,
    Consumes,
    Reads,
    Writes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Confidence {
    Exact,
    Probable,
    Heuristic,
}

impl Confidence {
    /// Ordinal strength for comparing two tiers — `Exact` is strongest, `Heuristic`
    /// weakest.
    fn ordinal(self) -> u8 {
        match self {
            Confidence::Heuristic => 0,
            Confidence::Probable => 1,
            Confidence::Exact => 2,
        }
    }

    /// The weaker (less certain) of two confidence tiers — used to fold a multi-hop
    /// chain's confidence down to its weakest link, since one heuristic hop makes the
    /// whole chain only as trustworthy as that hop.
    pub fn weaker(self, other: Confidence) -> Confidence {
        if self.ordinal() <= other.ordinal() {
            self
        } else {
            other
        }
    }

    /// Whether this tier meets or exceeds `min` in certainty — the basis for a
    /// `--min-confidence` style filter.
    pub fn at_least(self, min: Confidence) -> bool {
        self.ordinal() >= min.ordinal()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Edge {
    pub from: NodeId,
    pub to: NodeId,
    pub kind: EdgeKind,
    pub confidence: Confidence,
}

/// The language-agnostic symbol graph a project indexes into. Language adapters never
/// touch this directly — they emit `SymbolDecl`s (see `adapter.rs`) that the indexer
/// turns into `Node`s here.
#[derive(Debug, Default)]
pub struct SymbolGraph {
    nodes: HashMap<NodeId, Node>,
    edges: Vec<Edge>,
}

impl SymbolGraph {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_node(&mut self, node: Node) {
        self.nodes.insert(node.id.clone(), node);
    }

    pub fn insert_edge(&mut self, edge: Edge) {
        self.edges.push(edge);
    }

    pub fn node(&self, id: &NodeId) -> Option<&Node> {
        self.nodes.get(id)
    }

    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        self.nodes.values()
    }

    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}
