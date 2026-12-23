//! Parses a unified diff (`git diff` output, or any tool producing the same format) into
//! per-file touched line ranges on the *new* side of the diff — the side that matches
//! what's on disk (and therefore what was indexed) when the diff represents uncommitted
//! working-tree changes, which is the expected way this gets used: `git diff | impact
//! diff`, or an agent handing its about-to-apply patch straight to `impact_diff`.

use std::collections::HashMap;
use std::ops::Range;

/// Per-file touched line ranges, 1-indexed and half-open (`start..end`): one per run of
/// added or removed lines. Context lines are not touched — plain `git diff` puts three on
/// either side of a change, and counting them would treat the neighbouring functions they
/// belong to as changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiffTouches {
    pub files: HashMap<String, Vec<Range<usize>>>,
}

/// Parses unified diff text into per-file touched line ranges. Recognizes standard `git
/// diff` headers (`+++ b/path`, stripping the leading `a/`/`b/` git always adds), `@@
/// -oldStart,oldCount +newStart,newCount @@` hunk headers, and the `+`/`-`/context lines
/// those counts announce. Everything else (a binary-file notice, `diff --git` lines) is
/// silently skipped — an unparsed line is not an error, just not a change.
///
/// The counts, not the line's look, decide where a hunk ends: a removed line that itself
/// starts with `-- ` reads exactly like a `--- a/path` header.
pub fn parse_unified_diff(diff: &str) -> DiffTouches {
    let mut touches = DiffTouches::default();
    let mut current_file: Option<String> = None;
    let mut hunk: Option<Hunk> = None;

    for line in diff.lines() {
        if let Some(open) = hunk.as_mut().filter(|h| h.old_left > 0 || h.new_left > 0) {
            if let Some(line_touched) = open.advance(line) {
                if let Some(file) = &current_file {
                    touch(touches.files.entry(file.clone()).or_default(), line_touched);
                }
            }
            continue;
        }
        if let Some(path) = line.strip_prefix("+++ ") {
            current_file = normalize_diff_path(path);
        } else if let Some(header) = line.strip_prefix("@@ ") {
            hunk = Hunk::parse(header);
        }
    }

    touches
}

/// Adds `line` to the last range when it continues it, or starts a new one.
fn touch(ranges: &mut Vec<Range<usize>>, line: usize) {
    match ranges.last_mut() {
        Some(last) if last.contains(&line) => {}
        Some(last) if last.end == line => last.end += 1,
        _ => ranges.push(line..line + 1),
    }
}

/// A hunk being read: how many lines of each side its header still announces, and the
/// new-file line the next one belongs to.
struct Hunk {
    old_left: usize,
    new_left: usize,
    next_new_line: usize,
}

impl Hunk {
    /// Parses a hunk header (`-oldStart,oldCount +newStart,newCount @@`, with the leading
    /// `@@ ` already stripped by the caller). A count defaults to 1 when the header omits
    /// it. With `newCount` 0, `newStart` is the line *before* the deletion, which is also
    /// the one inside whatever still surrounds it.
    fn parse(header: &str) -> Option<Self> {
        let side = |sign: char| -> Option<(usize, usize)> {
            let part = header
                .split_whitespace()
                .find_map(|s| s.strip_prefix(sign))?;
            match part.split_once(',') {
                Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
                None => Some((part.parse().ok()?, 1)),
            }
        };
        let (_, old_left) = side('-')?;
        let (start, new_left) = side('+')?;
        Some(Self {
            old_left,
            new_left,
            next_new_line: start.max(1),
        })
    }

    /// Consumes one line of the hunk, returning the new-file line it touches, if any. A
    /// removed line touches the place it was removed from.
    fn advance(&mut self, line: &str) -> Option<usize> {
        let at = self.next_new_line;
        match line.as_bytes().first() {
            Some(b'+') => {
                self.new_left = self.new_left.saturating_sub(1);
                self.next_new_line += 1;
                Some(at)
            }
            Some(b'-') => {
                self.old_left = self.old_left.saturating_sub(1);
                Some(at)
            }
            // `\ No newline at end of file` is a remark, not a line of either side.
            Some(b'\\') => None,
            _ => {
                self.old_left = self.old_left.saturating_sub(1);
                self.new_left = self.new_left.saturating_sub(1);
                self.next_new_line += 1;
                None
            }
        }
    }
}

/// Strips a leading `a/`/`b/` (git's default prefixes) and the `/dev/null` sentinel for a
/// deleted file (nothing to map lines against there — a deleted file's blast radius is
/// everything that used to call into it, which needs the file's *old* content indexed,
/// not something a diff alone can recover).
fn normalize_diff_path(raw: &str) -> Option<String> {
    let path = raw.split('\t').next().unwrap_or(raw).trim();
    if path.is_empty() || path == "/dev/null" {
        return None;
    }
    let path = path
        .strip_prefix("b/")
        .or_else(|| path.strip_prefix("a/"))
        .unwrap_or(path);
    Some(path.to_string())
}
