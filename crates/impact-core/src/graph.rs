use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// What makes a method comparable with an interface's method spec for structural
/// satisfaction (see `linker::implementations`): the type it belongs to, and its
/// signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MethodShape {
    /// The type declaring this method, named the same way for every method it has —
    /// independent of which file each one sits in, since a Go type's methods can be
    /// spread across its package's files.
    pub owner: String,
    /// The parameter and result types, in a form two methods agree on exactly when their
    /// signatures match. `None` when the adapter can't state it — for an interface's spec,
    /// that keeps the whole interface out of satisfaction matching, since a type matching
    /// only part of an interface's method set isn't an implementation of it.
    pub signature: Option<String>,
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
    Field,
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
    /// `linker::implementations` can read it without a second lookup.
    pub method: Option<MethodShape>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EdgeKind {
    Calls,
    References,
    /// A class to the class or interface it extends. A dependency like `References`, and
    /// what the linker follows to find a method the class inherits instead of declaring.
    Extends,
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
