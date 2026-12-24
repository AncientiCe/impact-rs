use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::Serialize;

use crate::change::ChangeSpec;
use crate::diff::DiffTouches;
use crate::graph::{Confidence, ContractKind, EdgeKind, Node, NodeId, NodeKind, SymbolGraph};
use crate::linker::Resolver;

/// One reverse-dependent found while walking the blast radius, tagged with how
/// confidently the linker resolved the call/reference chain connecting it to what was
/// queried. `Exact` means every hop along the way resolved unambiguously; `Heuristic`
/// means at least one hop matched a bare short name against more than one candidate. A
/// multi-hop chain's confidence is its weakest link, not its first or last hop — one
/// heuristic hop makes the whole chain only as trustworthy as that hop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Dependent {
    pub path: String,
    /// File the dependent is declared in, relative to the project root — `""` if the
    /// graph has no location for it (shouldn't happen for a real symbol node).
    pub file: String,
    /// 1-indexed declaration line, matching `file` — `0` alongside an empty `file`.
    pub line: usize,
    pub confidence: Confidence,
    /// The intermediate dependents between the seed and this one, ordered nearest-seed
    /// first — the shortest BFS chain that connects them, not necessarily the only one.
    /// Always empty for a DIRECT entry (one hop from the seed, nothing intermediate to
    /// show) and, by default, for an INDIRECT entry too: only populated when `explain`
    /// is requested (see `apply_explain`), to keep a default report as compact as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub via: Vec<String>,
}

/// The blast radius of a change: who's affected directly, who's affected transitively
/// through them, which API routes / event types / database tables the affected symbols
/// touch, and which tests exercise any of it. Sorted, so the same graph always produces
/// the same report — determinism is the whole point of this tool.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct ImpactReport {
    pub direct: Vec<Dependent>,
    pub indirect: Vec<Dependent>,
    pub api: Vec<String>,
    pub events: Vec<String>,
    pub database: Vec<String>,
    /// How many of the dependents found (`direct` + `indirect`) are test functions —
    /// redundant with `affected_tests.len()`, kept as its own field since a plain count
    /// is what most tree-text/agent consumers actually want to read at a glance.
    pub tests: usize,
    /// The test dependents themselves (a subset of `direct`/`indirect`, already carrying
    /// their own file/line), so an agent can run exactly these instead of the whole
    /// suite. Sorted the same way `direct`/`indirect` are.
    pub affected_tests: Vec<Dependent>,
}

/// Drops `direct`/`indirect`/`affected_tests` entries below `min` confidence (and
/// recomputes `tests` to match `affected_tests.len()` afterward), leaving `api`/`events`/
/// `database` untouched — those don't carry a confidence tier of their own.
pub fn filter_min_confidence(mut report: ImpactReport, min: Confidence) -> ImpactReport {
    report.direct.retain(|d| d.confidence.at_least(min));
    report.indirect.retain(|d| d.confidence.at_least(min));
    report.affected_tests.retain(|d| d.confidence.at_least(min));
    report.tests = report.affected_tests.len();
    report
}

/// `compute_impact` always computes each INDIRECT entry's `via` chain (cheap — just
/// following BFS parent pointers already built while walking the graph), but a default
/// report should stay as compact as before `via` existed. Call this with `explain: false`
/// (the default everywhere it's wired up) to clear it back out; `explain: true` leaves it
/// populated.
pub fn apply_explain(mut report: ImpactReport, explain: bool) -> ImpactReport {
    if !explain {
        for d in report
            .direct
            .iter_mut()
            .chain(report.indirect.iter_mut())
            .chain(report.affected_tests.iter_mut())
        {
            d.via.clear();
        }
    }
    report
}

/// Computes the full blast radius of `seeds`: DIRECT (1-hop reverse dependents) and
/// INDIRECT (2+-hop reverse dependents), then the API/EVENTS/DATABASE contracts reachable
/// from the seeds or any of their dependents, and finally which of the dependents found
/// are test functions (`affected_tests`, plus its own count as `tests`).
///
/// "Reverse dependent" walks backward over `Calls`/`References` edges (who calls this),
/// `Imports` edges (whose loading runs this module scope — see `MODULE_SCOPE`), *and*
/// `Produces`/`Consumes`/`Reads`/`Writes` edges (who touches this contract) as one
/// unified graph. That last group matters when a seed is (or belongs to) a file that
/// declares an event type or is the only place a table name is written, rather than the
/// one calling into it — without it, querying an event's own definition file would report
/// nothing, even though every producer and consumer of that event is exactly its blast
/// radius.
///
/// `Implements` edges are walked both ways: a method implementing an interface's spec
/// depends on the spec (changing the spec breaks it), and the spec depends on the method
/// (changing the method stops its type satisfying the interface, which reaches every call
/// made through the interface).
fn compute_impact(graph: &SymbolGraph, seeds: HashSet<NodeId>) -> ImpactReport {
    let mut callers: HashMap<NodeId, Vec<(NodeId, Confidence)>> = HashMap::new();
    for edge in graph.edges() {
        if matches!(
            edge.kind,
            EdgeKind::Calls
                | EdgeKind::References
                | EdgeKind::Extends
                | EdgeKind::Imports
                | EdgeKind::Produces
                | EdgeKind::Consumes
                | EdgeKind::Reads
                | EdgeKind::Writes
        ) {
            callers
                .entry(edge.to.clone())
                .or_default()
                .push((edge.from.clone(), edge.confidence));
        }
        if edge.kind == EdgeKind::Implements {
            for (to, from) in [(&edge.to, &edge.from), (&edge.from, &edge.to)] {
                callers
                    .entry(to.clone())
                    .or_default()
                    .push((from.clone(), edge.confidence));
            }
        }
    }

    let mut direct: BTreeMap<String, (Confidence, NodeId)> = BTreeMap::new();
    let mut indirect: BTreeMap<String, (Confidence, NodeId)> = BTreeMap::new();
    let mut visited: HashSet<NodeId> = seeds.clone();
    // A seed is definitionally certain — the first hop off of it inherits the edge's own
    // confidence unmodified, which `weaker` below achieves by starting at `Exact`.
    let mut node_confidence: HashMap<NodeId, Confidence> = HashMap::new();
    // BFS parent pointers, for reconstructing an INDIRECT entry's `via` chain back to
    // (but not including) the nearest seed — see `via_chain`.
    let mut parent: HashMap<NodeId, NodeId> = HashMap::new();

    let mut frontier: Vec<NodeId> = seeds.iter().cloned().collect();
    let mut hop = 0;
    while !frontier.is_empty() {
        hop += 1;
        // Every caller this hop reaches for the first time, with the strongest edge into
        // it from this hop's frontier and the frontier node that edge comes from. Taking
        // the first edge visited instead made a dependent's confidence — and, when that
        // came out `Heuristic`, whether its own callers were reported at all — depend on
        // the order a hash set handed out the seeds, which differs every run. Ties go to
        // the smaller `NodeId`, so the `via` chain is as stable as the rest.
        let mut reached: BTreeMap<NodeId, (Confidence, NodeId)> = BTreeMap::new();
        for node_id in &frontier {
            let Some(node_callers) = callers.get(node_id) else {
                continue;
            };
            let incoming = node_confidence
                .get(node_id)
                .copied()
                .unwrap_or(Confidence::Exact);
            for (caller, edge_confidence) in node_callers {
                if visited.contains(caller) {
                    continue;
                }
                let confidence = incoming.weaker(*edge_confidence);
                reached
                    .entry(caller.clone())
                    .and_modify(|(best, via)| {
                        let stronger = confidence != *best && confidence.at_least(*best);
                        if stronger || (confidence == *best && node_id < via) {
                            *best = confidence;
                            *via = node_id.clone();
                        }
                    })
                    .or_insert((confidence, node_id.clone()));
            }
        }

        let mut next = Vec::new();
        for (caller, (confidence, via)) in reached {
            visited.insert(caller.clone());
            node_confidence.insert(caller.clone(), confidence);
            parent.insert(caller.clone(), via);
            let name = graph
                .node(&caller)
                .map(|n| n.qualified_path.clone())
                .unwrap_or_else(|| caller.to_string());
            let bucket = if hop == 1 { &mut direct } else { &mut indirect };
            bucket
                .entry(name)
                .and_modify(|(c, _)| *c = (*c).weaker(confidence))
                .or_insert((confidence, caller.clone()));
            // `Heuristic` is the weakest evidence this tool produces (a bare short name
            // matching more than one candidate) — still worth reporting (over-report
            // rather than miss a caller), but not worth trusting as a stepping stone for
            // further hops: chasing *its* callers would compound one already-ambiguous
            // match into an unbounded fan-out of further guesses, most of them unrelated
            // to what was actually queried. Direct/indirect entries reached only by
            // continuing past a `Heuristic` hop are dropped here rather than surfaced,
            // not filtered out after the fact.
            if confidence != Confidence::Heuristic {
                next.push(caller);
            }
        }
        frontier = next;
    }

    let mut api: BTreeSet<String> = BTreeSet::new();
    let mut events: BTreeSet<String> = BTreeSet::new();
    let mut database: BTreeSet<String> = BTreeSet::new();
    for edge in graph.edges() {
        if !matches!(
            edge.kind,
            EdgeKind::Produces | EdgeKind::Consumes | EdgeKind::Reads | EdgeKind::Writes
        ) {
            continue;
        }
        if !visited.contains(&edge.from) {
            continue;
        }
        let Some(contract) = graph.node(&edge.to) else {
            continue;
        };
        let NodeKind::Contract(kind) = contract.kind else {
            continue;
        };
        match kind {
            ContractKind::ApiRoute => {
                api.insert(contract.qualified_path.clone());
            }
            ContractKind::Event => {
                events.insert(contract.qualified_path.clone());
            }
            ContractKind::Table => {
                database.insert(contract.qualified_path.clone());
            }
            ContractKind::Test => {}
        }
    }

    let to_dependent = |path: String, confidence: Confidence, id: &NodeId| {
        let (file, line) = graph
            .node(id)
            .map(|n| (n.file.clone(), n.line))
            .unwrap_or_default();
        Dependent {
            path,
            file,
            line,
            confidence,
            via: via_chain(graph, &parent, &seeds, id),
        }
    };

    let mut affected_tests: BTreeMap<String, Dependent> = BTreeMap::new();
    for (path, (confidence, id)) in direct.iter().chain(indirect.iter()) {
        if graph.node(id).is_some_and(|n| n.is_test) {
            affected_tests.insert(path.clone(), to_dependent(path.clone(), *confidence, id));
        }
    }
    let tests = affected_tests.len();

    ImpactReport {
        direct: direct
            .into_iter()
            .map(|(path, (confidence, id))| to_dependent(path, confidence, &id))
            .collect(),
        indirect: indirect
            .into_iter()
            .map(|(path, (confidence, id))| to_dependent(path, confidence, &id))
            .collect(),
        api: api.into_iter().collect(),
        events: events.into_iter().collect(),
        database: database.into_iter().collect(),
        tests,
        affected_tests: affected_tests.into_values().collect(),
    }
}

/// Walks `parent` back from `id` toward the seed that reached it, collecting each
/// intermediate node's qualified path (nearest-seed first), stopping once the walk
/// reaches a seed without including the seed itself. For a DIRECT entry (`parent[id]` is
/// already a seed) this returns empty, matching `Dependent::via`'s documented behavior.
fn via_chain(
    graph: &SymbolGraph,
    parent: &HashMap<NodeId, NodeId>,
    seeds: &HashSet<NodeId>,
    id: &NodeId,
) -> Vec<String> {
    let mut chain = Vec::new();
    let mut current = id.clone();
    while let Some(p) = parent.get(&current) {
        if seeds.contains(p) {
            break;
        }
        chain.push(p.clone());
        current = p.clone();
    }
    chain.reverse();
    chain
        .into_iter()
        .filter_map(|id| graph.node(&id).map(|n| n.qualified_path.clone()))
        .collect()
}

/// How many `Dependent`s a `summarize` file-group shows inline before truncating to just
/// a count — small enough that a single-file group basically never itself blows a result
/// size budget, large enough that a group of 2-3 rarely gets truncated at all.
pub const DEFAULT_SUMMARY_GROUP_LIMIT: usize = 3;

/// Per-category counts of a full `ImpactReport`, kept even where `summarize` otherwise
/// drops or groups the underlying entries — so a summary never has to be read as "we don't
/// know how many there really were."
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
pub struct SummaryCounts {
    pub direct: usize,
    pub indirect: usize,
    pub api: usize,
    pub events: usize,
    pub database: usize,
    pub tests: usize,
}

/// One file's worth of INDIRECT dependents, grouped for `summarize`: `count` is always the
/// true total for this file, `shown` is capped at the group limit given to `summarize` (in
/// declaration-line order) regardless of whether truncation happened — comparing
/// `shown.len()` to `count` tells a caller whether there's more.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct IndirectFileGroup {
    pub file: String,
    pub count: usize,
    pub shown: Vec<Dependent>,
}

/// A compact rendering of an `ImpactReport`, built for callers where the full report (every
/// INDIRECT entry listed individually) risks exceeding a result-size budget — an MCP tool
/// result token cap, a terminal's usable scrollback. Unlike truncating the full report's
/// JSON/text after the fact, this is computed from the report's own data: every category's
/// true count survives (`counts`), DIRECT entries stay listed in full (that bucket is
/// usually small — it's INDIRECT, which fans out per transitive caller, that blows up), and
/// INDIRECT entries are grouped and counted by file with only the first few shown per
/// group. Nothing here is invented or guessed at — every number is exact, just aggregated.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SummaryReport {
    pub counts: SummaryCounts,
    pub direct: Vec<Dependent>,
    pub indirect_by_file: Vec<IndirectFileGroup>,
    pub api: Vec<String>,
    pub events: Vec<String>,
    pub database: Vec<String>,
}

/// Builds a `SummaryReport` from `report`, showing at most `per_file_limit` entries inline
/// per INDIRECT file group (see `IndirectFileGroup`). Groups are ordered by file path —
/// alphabetical, not by size — for the same reason every other report in this project is
/// sorted: the same graph must always produce the same summary.
pub fn summarize(report: &ImpactReport, per_file_limit: usize) -> SummaryReport {
    let counts = SummaryCounts {
        direct: report.direct.len(),
        indirect: report.indirect.len(),
        api: report.api.len(),
        events: report.events.len(),
        database: report.database.len(),
        tests: report.tests,
    };

    let mut by_file: BTreeMap<String, Vec<Dependent>> = BTreeMap::new();
    for dependent in &report.indirect {
        by_file
            .entry(dependent.file.clone())
            .or_default()
            .push(dependent.clone());
    }

    let indirect_by_file = by_file
        .into_iter()
        .map(|(file, mut dependents)| {
            dependents.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.path.cmp(&b.path)));
            let count = dependents.len();
            dependents.truncate(per_file_limit);
            IndirectFileGroup {
                file,
                count,
                shown: dependents,
            }
        })
        .collect();

    SummaryReport {
        counts,
        direct: report.direct.clone(),
        indirect_by_file,
        api: report.api.clone(),
        events: report.events.clone(),
        database: report.database.clone(),
    }
}

/// File-mode query: the blast radius of every symbol declared in `file`.
///
/// The file's own module scope (see `MODULE_SCOPE`) isn't seeded: every file that imports
/// anything has one, and seeding it would report every importer of `file` whether or not
/// `file` runs anything on load. When it does, the top-level call's target is itself one
/// of the seeds or reached from one, and the module scope — importers and all — follows
/// from that edge instead.
pub fn compute_file_impact(graph: &SymbolGraph, file: &str) -> ImpactReport {
    let seeds: HashSet<NodeId> = graph
        .nodes()
        .filter(|n| n.file == file && !matches!(n.kind, NodeKind::Module))
        .map(|n| n.id.clone())
        .collect();
    compute_impact(graph, seeds)
}

/// Symbol-mode query: the blast radius of one resolved path, seeded via the same tiered
/// resolution as call-site linking (see `Resolver`). Returns `None` if `path` doesn't
/// resolve to anything in the graph — a `--change` target the indexed project has never
/// heard of, most likely a typo.
pub fn compute_symbol_impact(graph: &SymbolGraph, path: &str) -> Option<ImpactReport> {
    let resolver = Resolver::build(graph);
    let ids = match resolver.resolve(path) {
        Some((ids, _confidence)) => ids,
        None => resolver.values(path)?,
    };
    Some(compute_impact(graph, ids.into_iter().collect()))
}

/// Change-mode query: resolves `spec`'s target path and computes its blast radius — see
/// `ChangeSpec::target_path` for how each change kind maps to a resolvable path.
pub fn compute_change_impact(graph: &SymbolGraph, spec: &ChangeSpec) -> Option<ImpactReport> {
    if let ChangeSpec::RemoveField { type_path, field } = spec {
        if let Some(ids) = Resolver::build(graph).field(type_path, field) {
            return Some(compute_impact(graph, ids.into_iter().collect()));
        }
    }
    compute_symbol_impact(graph, &spec.target_path())
}

/// Diff-mode query: the blast radius of every symbol a diff's touched lines fall inside,
/// across every file the diff mentions. Each symbol's own `[line, end_line]` span (see
/// `SymbolDecl::end_line`) is matched against the diff's touched ranges by overlap —
/// still a structural approximation, not precise AST containment (a symbol's span is its
/// outermost declaration node, e.g. a whole `impl` block or `fn`, not per-statement), but
/// no longer the coarser "nearest preceding declaration" guess: a touched range entirely
/// inside a function's body is now matched directly by its span, not inferred from
/// declaration order.
pub fn compute_diff_impact(graph: &SymbolGraph, touches: &DiffTouches) -> ImpactReport {
    let mut seeds: HashSet<NodeId> = HashSet::new();

    for (file, ranges) in &touches.files {
        let candidates: Vec<&Node> = graph
            .nodes()
            .filter(|n| &n.file == file && !matches!(n.kind, NodeKind::Module))
            .collect();

        for line in ranges.iter().cloned().flatten() {
            let touched: Vec<&Node> = candidates
                .iter()
                .copied()
                .filter(|n| n.line <= line && line <= n.end_line.max(n.line))
                .collect();
            // A line inside a method changes the method. Its class is only the wrapper
            // around it: counting that as changed too would report everything that names
            // the class, whichever method it uses. A field is different: whatever makes
            // something of the type has to know about a new one.
            let is_wrapper = |n: &Node| matches!(n.kind, NodeKind::Type | NodeKind::Trait);
            let is_code = |n: &Node| !is_wrapper(n) && n.kind != NodeKind::Value;
            let in_member = touched.iter().any(|n| is_code(n));
            seeds.extend(
                touched
                    .iter()
                    .filter(|n| !(in_member && is_wrapper(n)))
                    .map(|n| n.id.clone()),
            );
        }
    }

    compute_impact(graph, seeds)
}
