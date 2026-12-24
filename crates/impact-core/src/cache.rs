use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{params, Connection, Transaction};

use crate::adapter::{ContractRef, ContractRole, RefDecl, RefTarget};
use crate::graph::{ContractKind, Edge, EdgeKind, Node, SymbolGraph};

/// Bumped whenever the table shapes below change in a way an already-cached database
/// can't transparently keep using (a new column, a changed meaning for an existing one).
/// `migrate` compares this against the database's own `PRAGMA user_version` and wipes
/// every table before recreating them on a mismatch — simpler and safer than writing a
/// column-by-column migration for a local, fully-rebuildable index cache.
const SCHEMA_VERSION: i32 = 11;

/// The build of `impact` that wrote a cache, recorded in the `meta` table. A cache is
/// only reusable when this matches the running build: content hashes tell us whether a
/// *file* changed, but say nothing about whether the *extractor* did, so a cache written
/// by an older build can be full of symbols the current adapters would now extract
/// differently (or would extract at all). Without this check an upgrade left every
/// unchanged file skipped and its stale symbols in place until someone ran `--force`.
const EXTRACTOR_VERSION: &str = env!("CARGO_PKG_VERSION");

/// What the indexer reads out of one file.
pub struct IndexedFile {
    pub file: String,
    pub content_hash: String,
    pub nodes: Vec<Node>,
    pub refs: Vec<StoredRef>,
    pub contract_refs: Vec<ContractRef>,
}

/// A reference the way the cache keeps it. Making one follows its target as deep as the code
/// is nested, for which not every thread has the stack.
pub struct StoredRef {
    from_qualified_path: String,
    to_name: String,
    kind: String,
    to_target: String,
}

impl StoredRef {
    pub fn new(r: RefDecl) -> Result<Self> {
        Ok(Self {
            kind: serde_json::to_string(&r.kind)?,
            to_target: target_json(&r.to_target)?,
            from_qualified_path: r.from_qualified_path,
            to_name: r.to_name,
        })
    }
}

/// Per-project SQLite-backed cache of the last-indexed graph, keyed by file content hash
/// so unchanged files can skip re-parsing on the next index run.
pub struct Cache {
    conn: Connection,
}

impl Cache {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating cache directory {}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("opening cache database {}", path.display()))?;
        Self::migrate(&conn)?;
        Ok(Self { conn })
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::migrate(&conn)?;
        Ok(Self { conn })
    }

    fn migrate(conn: &Connection) -> Result<()> {
        let stored_version: i32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        // A brand-new cache (no `nodes` table yet) is never "stale" — it just hasn't been
        // stamped with a version yet, so skip the wipe (a no-op on empty tables anyway)
        // and the message that would otherwise print on every first-time `impact index`.
        let has_existing_tables: bool = conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'nodes'",
            [],
            |row| row.get::<_, i64>(0),
        )? > 0;
        if has_existing_tables && stored_version < SCHEMA_VERSION {
            eprintln!(
                "impact: cache schema changed (v{stored_version} -> v{SCHEMA_VERSION}), wiping and re-indexing from scratch"
            );
            conn.execute_batch(
                "
                DROP TABLE IF EXISTS meta;
                DROP TABLE IF EXISTS file_hashes;
                DROP TABLE IF EXISTS nodes;
                DROP TABLE IF EXISTS edges;
                DROP TABLE IF EXISTS refs;
                DROP TABLE IF EXISTS contract_refs;
                ",
            )?;
        }
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS file_hashes (
                file TEXT PRIMARY KEY,
                content_hash TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS nodes (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                qualified_path TEXT NOT NULL,
                file TEXT NOT NULL,
                line INTEGER NOT NULL,
                end_line INTEGER NOT NULL DEFAULT 0,
                language TEXT NOT NULL,
                is_test INTEGER NOT NULL DEFAULT 0,
                is_generated INTEGER NOT NULL DEFAULT 0,
                is_default_export INTEGER NOT NULL DEFAULT 0,
                is_abstract INTEGER NOT NULL DEFAULT 0,
                method TEXT
            );
            CREATE INDEX IF NOT EXISTS nodes_file_idx ON nodes(file);
            CREATE TABLE IF NOT EXISTS edges (
                from_id TEXT NOT NULL,
                to_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                confidence TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS refs (
                file TEXT NOT NULL,
                from_qualified_path TEXT NOT NULL,
                to_name TEXT NOT NULL,
                kind TEXT NOT NULL,
                to_target TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS refs_file_idx ON refs(file);
            CREATE TABLE IF NOT EXISTS contract_refs (
                file TEXT NOT NULL,
                contract_kind TEXT NOT NULL,
                contract_id TEXT NOT NULL,
                symbol_name TEXT NOT NULL,
                role TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS contract_refs_file_idx ON contract_refs(file);
            ",
        )?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Ok(())
    }

    /// Checks the cache against the running build's `EXTRACTOR_VERSION`, wiping it when
    /// they disagree (a cache written by a different build of `impact`), and re-stamping
    /// it either way. Returns whether a wipe happened, so the caller can say so.
    ///
    /// An empty cache is never "stale" — there's nothing in it that a previous extractor
    /// could have gotten wrong — so a first-ever index stamps the version silently
    /// instead of announcing a rebuild of nothing.
    pub fn ensure_extractor_version(&mut self) -> Result<bool> {
        let stored: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'extractor_version'",
                [],
                |row| row.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?;

        let matches_current = stored.as_deref() == Some(EXTRACTOR_VERSION);
        let has_content: bool =
            self.conn
                .query_row("SELECT COUNT(*) FROM file_hashes", [], |row| {
                    row.get::<_, i64>(0)
                })?
                > 0;
        let wiped = !matches_current && has_content;
        if wiped {
            self.clear()?;
        }
        if !matches_current {
            self.conn.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('extractor_version', ?1)",
                params![EXTRACTOR_VERSION],
            )?;
        }
        Ok(wiped)
    }

    /// Drops every trace of files that are no longer on disk — `seen` is every file the
    /// current index run walked (parsed or skipped), so anything cached outside that set
    /// has been deleted or renamed since. Returns how many were pruned.
    ///
    /// Without this, a deleted file's nodes and refs lived in the cache forever and kept
    /// showing up in blast radii, pointing at a path the user could no longer open.
    pub fn prune_missing(&mut self, seen: &HashSet<String>) -> Result<usize> {
        let cached: Vec<String> = {
            let mut stmt = self.conn.prepare("SELECT file FROM file_hashes")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };
        let missing: Vec<&String> = cached.iter().filter(|f| !seen.contains(*f)).collect();
        if missing.is_empty() {
            return Ok(0);
        }

        let tx = self.conn.transaction()?;
        for file in &missing {
            tx.execute("DELETE FROM nodes WHERE file = ?1", params![file])?;
            tx.execute("DELETE FROM refs WHERE file = ?1", params![file])?;
            tx.execute("DELETE FROM contract_refs WHERE file = ?1", params![file])?;
            tx.execute("DELETE FROM file_hashes WHERE file = ?1", params![file])?;
        }
        tx.commit()?;
        Ok(missing.len())
    }

    /// The content hash of every cached file.
    pub fn file_hashes(&self) -> Result<HashMap<String, String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT file, content_hash FROM file_hashes")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Wipes every table — for a forced full re-index that shouldn't trust any previous
    /// content-hash skip, e.g. after upgrading `impact` itself changes how symbols are
    /// extracted.
    pub fn clear(&mut self) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM file_hashes", [])?;
        tx.execute("DELETE FROM nodes", [])?;
        tx.execute("DELETE FROM edges", [])?;
        tx.execute("DELETE FROM refs", [])?;
        tx.execute("DELETE FROM contract_refs", [])?;
        tx.commit()?;
        Ok(())
    }

    /// Replaces everything previously indexed from each of `files`, and records its content
    /// hash as its current state, all in one transaction. Edges aren't touched here — they
    /// depend on the whole project's symbol table, not one file, so the indexer recomputes
    /// them separately via `all_refs`/`all_contract_refs` + `replace_edges` after every file
    /// has been (re)indexed.
    pub fn replace_files(&mut self, files: &[IndexedFile]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for indexed in files {
            let file = &indexed.file;
            tx.prepare_cached("DELETE FROM nodes WHERE file = ?1")?
                .execute(params![file])?;
            insert_nodes(&tx, &indexed.nodes)?;
            tx.prepare_cached("DELETE FROM refs WHERE file = ?1")?
                .execute(params![file])?;
            let mut insert = tx.prepare_cached(
                "INSERT INTO refs (file, from_qualified_path, to_name, kind, to_target)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for r in &indexed.refs {
                insert.execute(params![
                    file,
                    r.from_qualified_path,
                    r.to_name,
                    r.kind,
                    r.to_target
                ])?;
            }
            tx.prepare_cached("DELETE FROM contract_refs WHERE file = ?1")?
                .execute(params![file])?;
            let mut insert = tx.prepare_cached(
                "INSERT INTO contract_refs (file, contract_kind, contract_id, symbol_name, role)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for cr in &indexed.contract_refs {
                let kind_json = serde_json::to_string(&cr.contract_kind)?;
                let role = role_to_str(cr.role);
                insert.execute(params![
                    file,
                    kind_json,
                    cr.contract_id,
                    cr.symbol_name,
                    role
                ])?;
            }
            tx.prepare_cached(
                "INSERT OR REPLACE INTO file_hashes (file, content_hash) VALUES (?1, ?2)",
            )?
            .execute(params![file, indexed.content_hash])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Every reference indexed across the whole project, regardless of which files were
    /// (re)parsed on this run — the linker needs the full set to resolve cross-file calls.
    pub fn all_refs(&self) -> Result<Vec<RefDecl>> {
        let mut stmt = self
            .conn
            .prepare("SELECT from_qualified_path, to_name, kind, to_target FROM refs")?;
        let rows = stmt.query_map([], |row| {
            let from_qualified_path: String = row.get(0)?;
            let to_name: String = row.get(1)?;
            let kind_json: String = row.get(2)?;
            let target_json: String = row.get(3)?;
            Ok((from_qualified_path, to_name, kind_json, target_json))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (from_qualified_path, to_name, kind_json, target_json) = row?;
            let kind: EdgeKind = serde_json::from_str(&kind_json)?;
            let to_target: RefTarget = serde_json::from_str(&target_json)?;
            out.push(RefDecl {
                from_qualified_path,
                to_name,
                kind,
                to_target,
            });
        }
        Ok(out)
    }

    /// Every contract reference indexed across the whole project — same rationale as
    /// `all_refs`.
    pub fn all_contract_refs(&self) -> Result<Vec<ContractRef>> {
        let mut stmt = self
            .conn
            .prepare("SELECT contract_kind, contract_id, symbol_name, role FROM contract_refs")?;
        let rows = stmt.query_map([], |row| {
            let contract_kind_json: String = row.get(0)?;
            let contract_id: String = row.get(1)?;
            let symbol_name: String = row.get(2)?;
            let role_str: String = row.get(3)?;
            Ok((contract_kind_json, contract_id, symbol_name, role_str))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (contract_kind_json, contract_id, symbol_name, role_str) = row?;
            let contract_kind: ContractKind = serde_json::from_str(&contract_kind_json)?;
            let Some(role) = role_from_str(&role_str) else {
                continue;
            };
            out.push(ContractRef {
                contract_kind,
                contract_id,
                symbol_name,
                role,
            });
        }
        Ok(out)
    }

    /// Inserts or replaces a set of nodes without deleting anything file-scoped first —
    /// for nodes that don't belong to one file the way a parsed symbol does, namely the
    /// `Contract` nodes the indexer synthesizes for API routes and database tables (an
    /// identity that's referenced into existence — a `.route()` call or a `FROM` clause
    /// — rather than declared the way an event's marker-trait `impl` declares it).
    pub fn upsert_nodes(&mut self, nodes: &[Node]) -> Result<()> {
        let tx = self.conn.transaction()?;
        insert_nodes(&tx, nodes)?;
        tx.commit()?;
        Ok(())
    }

    /// Wholesale-replaces the edges table. Edges are cheap to fully recompute from
    /// `all_refs`/`all_contract_refs` on every index run, so there's no incremental edge
    /// cache to keep in sync — simpler, and correctness doesn't depend on tracking which
    /// edges a changed file's refs used to produce.
    pub fn replace_edges(&mut self, edges: &[Edge]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM edges", [])?;
        let mut insert = tx.prepare_cached(
            "INSERT INTO edges (from_id, to_id, kind, confidence) VALUES (?1, ?2, ?3, ?4)",
        )?;
        for edge in edges {
            let kind_json = serde_json::to_string(&edge.kind)?;
            let confidence_json = serde_json::to_string(&edge.confidence)?;
            insert.execute(params![edge.from.0, edge.to.0, kind_json, confidence_json])?;
        }
        drop(insert);
        tx.commit()?;
        Ok(())
    }

    /// Loads the entire cached graph into memory for querying. Fine at this project's
    /// scale (an agent-session workload); revisit if it ever needs to avoid a full load.
    pub fn load_graph(&self) -> Result<SymbolGraph> {
        let mut graph = SymbolGraph::new();

        let mut node_stmt = self.conn.prepare(
            "SELECT id, kind, qualified_path, file, line, end_line, language, is_test, is_generated, is_default_export, is_abstract, method FROM nodes",
        )?;
        let node_rows = node_stmt.query_map([], |row| {
            let id: String = row.get(0)?;
            let kind_json: String = row.get(1)?;
            let qualified_path: String = row.get(2)?;
            let file: String = row.get(3)?;
            let line: i64 = row.get(4)?;
            let end_line: i64 = row.get(5)?;
            let language: String = row.get(6)?;
            let is_test: i64 = row.get(7)?;
            let is_generated: i64 = row.get(8)?;
            let is_default_export: i64 = row.get(9)?;
            let is_abstract: i64 = row.get(10)?;
            let method: Option<String> = row.get(11)?;
            Ok((
                id,
                kind_json,
                qualified_path,
                file,
                line,
                end_line,
                language,
                is_test,
                is_generated,
                is_default_export,
                is_abstract,
                method,
            ))
        })?;
        for row in node_rows {
            let (
                id,
                kind_json,
                qualified_path,
                file,
                line,
                end_line,
                language,
                is_test,
                is_generated,
                is_default_export,
                is_abstract,
                method,
            ) = row?;
            let kind = serde_json::from_str(&kind_json)?;
            graph.insert_node(Node {
                id: crate::graph::NodeId(id),
                kind,
                qualified_path,
                file,
                line: line as usize,
                end_line: end_line as usize,
                language,
                is_test: is_test != 0,
                is_generated: is_generated != 0,
                is_default_export: is_default_export != 0,
                is_abstract: is_abstract != 0,
                method: method.as_deref().map(serde_json::from_str).transpose()?,
            });
        }

        let mut edge_stmt = self
            .conn
            .prepare("SELECT from_id, to_id, kind, confidence FROM edges")?;
        let edge_rows = edge_stmt.query_map([], |row| {
            let from_id: String = row.get(0)?;
            let to_id: String = row.get(1)?;
            let kind_json: String = row.get(2)?;
            let confidence_json: String = row.get(3)?;
            Ok((from_id, to_id, kind_json, confidence_json))
        })?;
        for row in edge_rows {
            let (from_id, to_id, kind_json, confidence_json) = row?;
            let kind = serde_json::from_str(&kind_json)?;
            let confidence = serde_json::from_str(&confidence_json)?;
            graph.insert_edge(Edge {
                from: crate::graph::NodeId(from_id),
                to: crate::graph::NodeId(to_id),
                kind,
                confidence,
            });
        }

        Ok(graph)
    }
}

/// How deeply JSON can be nested for `serde_json` to read it back.
const MAX_NESTING: usize = 127;

fn target_json(target: &RefTarget) -> Result<String> {
    let json = serde_json::to_string(target)?;
    // Brackets in strings only make it look deeper.
    let mut depth = 0usize;
    let mut deepest = 0;
    for byte in json.bytes() {
        match byte {
            b'{' | b'[' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    match deepest > MAX_NESTING {
        true => Ok(serde_json::to_string(&target.without_expressions())?),
        false => Ok(json),
    }
}

fn insert_nodes(tx: &Transaction, nodes: &[Node]) -> Result<()> {
    let mut insert = tx.prepare_cached(
        "INSERT OR REPLACE INTO nodes (id, kind, qualified_path, file, line, end_line, language, is_test, is_generated, is_default_export, is_abstract, method)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
    )?;
    for node in nodes {
        let kind_json = serde_json::to_string(&node.kind)?;
        insert.execute(params![
            node.id.0,
            kind_json,
            node.qualified_path,
            node.file,
            node.line as i64,
            node.end_line as i64,
            node.language,
            node.is_test as i64,
            node.is_generated as i64,
            node.is_default_export as i64,
            node.is_abstract as i64,
            node.method
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
        ])?;
    }
    Ok(())
}

fn role_to_str(role: ContractRole) -> &'static str {
    match role {
        ContractRole::Produces => "produces",
        ContractRole::Consumes => "consumes",
        ContractRole::Reads => "reads",
        ContractRole::Writes => "writes",
    }
}

fn role_from_str(s: &str) -> Option<ContractRole> {
    match s {
        "produces" => Some(ContractRole::Produces),
        "consumes" => Some(ContractRole::Consumes),
        "reads" => Some(ContractRole::Reads),
        "writes" => Some(ContractRole::Writes),
        _ => None,
    }
}
