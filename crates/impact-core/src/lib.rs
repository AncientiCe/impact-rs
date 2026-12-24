pub mod adapter;
pub mod cache;
pub mod change;
pub mod config;
pub mod diff;
pub mod directories;
pub mod engine;
pub mod followed;
pub mod graph;
pub mod indexer;
mod library;
pub mod linker;
pub mod receivers;
pub mod scope;
pub mod typed;
pub mod visible;
pub mod workspace;

pub use adapter::{
    ContractRef, ContractRole, FileAst, LanguageAdapter, PackageDecl, PackageDependency, RefDecl,
    RefTarget, SymbolDecl, EXTERNAL, IMPORTED, MODULE_SCOPE,
};
pub use cache::Cache;
pub use change::{parse_change, ChangeSpec, ParseChangeError};
pub use config::{DetectorConfig, EventStrategy, IndexConfig};
pub use diff::{parse_unified_diff, DiffTouches};
pub use engine::{
    apply_explain, compute_change_impact, compute_diff_impact, compute_file_impact,
    compute_symbol_impact, filter_min_confidence, summarize, Dependent, ImpactReport,
    IndirectFileGroup, SummaryCounts, SummaryReport, DEFAULT_SUMMARY_GROUP_LIMIT,
};
pub use graph::{
    Confidence, ContractKind, Edge, EdgeKind, Manner, MethodShape, Mode, Node, NodeId, NodeKind,
    ParameterShape, SymbolGraph,
};
pub use indexer::{IndexStats, Indexer};
pub use linker::{link, Resolver};
pub use scope::{Bindings, FileScope};
pub use workspace::{
    cross_project_matches, CrossProjectMatch, LinkConfidence, Workspace, WorkspaceImpactReport,
    WorkspaceLink, WorkspaceProject,
};
