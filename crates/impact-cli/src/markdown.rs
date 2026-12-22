//! Renders a report as GitHub-flavoured markdown (`impact diff --markdown`): the body of
//! the comment the GitHub Action (`action.yml`) posts on a pull request.

use std::fmt::Write;

use impact_core::{Confidence, ContractKind, CrossProjectMatch, Dependent, ImpactReport};

/// Entries shown per list. GitHub rejects a comment over 65,536 characters, and nobody
/// reads a list that long anyway; the table above the lists always has the real counts.
const LIST_LIMIT: usize = 25;

pub fn render(report: &ImpactReport, cross_project: Option<&[CrossProjectMatch]>) -> String {
    let cross_project = cross_project.unwrap_or_default();
    let mut out = String::from("## Impact report\n\n");

    let nothing_found = report.direct.is_empty()
        && report.indirect.is_empty()
        && report.api.is_empty()
        && report.events.is_empty()
        && report.database.is_empty()
        && cross_project.is_empty();
    if nothing_found {
        out.push_str(
            "No callers, API routes, events, database tables or tests found for the changed lines.\n\n",
        );
    } else {
        out.push_str(
            "| Direct callers | Indirect callers | API routes | Events | Database tables | Affected tests |\n\
             |---:|---:|---:|---:|---:|---:|\n",
        );
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} |\n",
            report.direct.len(),
            report.indirect.len(),
            report.api.len(),
            report.events.len(),
            report.database.len(),
            report.tests
        );
        section(&mut out, "API routes", names(&report.api));
        section(&mut out, "Events", names(&report.events));
        section(&mut out, "Database tables", names(&report.database));
        section(&mut out, "Other projects", project_matches(cross_project));
        section(&mut out, "Direct callers", dependents(&report.direct));
        collapsed(&mut out, "Indirect callers", dependents(&report.indirect));
        collapsed(
            &mut out,
            "Affected tests",
            dependents(&report.affected_tests),
        );
    }

    out.push_str(
        "`impact` only sees calls written out in the source, so a short report doesn't prove \
         nothing else is affected.\n",
    );
    out
}

fn section(out: &mut String, title: &str, items: Vec<String>) {
    if !items.is_empty() {
        let _ = writeln!(out, "### {title}\n");
        list(out, &items);
    }
}

fn collapsed(out: &mut String, title: &str, items: Vec<String>) {
    if !items.is_empty() {
        let _ = writeln!(
            out,
            "<details>\n<summary>{title} ({})</summary>\n",
            items.len()
        );
        list(out, &items);
        out.push_str("</details>\n\n");
    }
}

fn list(out: &mut String, items: &[String]) {
    for item in items.iter().take(LIST_LIMIT) {
        let _ = writeln!(out, "- {item}");
    }
    if items.len() > LIST_LIMIT {
        let _ = writeln!(out, "- …and {} more", items.len() - LIST_LIMIT);
    }
    out.push('\n');
}

fn names(names: &[String]) -> Vec<String> {
    names.iter().map(|name| code(name)).collect()
}

fn dependents(dependents: &[Dependent]) -> Vec<String> {
    dependents
        .iter()
        .map(|d| {
            let mut item = code(&d.path);
            if !d.file.is_empty() {
                let _ = write!(item, " ({})", code(&format!("{}:{}", d.file, d.line)));
            }
            match d.confidence {
                Confidence::Exact => {}
                Confidence::Probable => item.push_str(" _probable_"),
                Confidence::Heuristic => item.push_str(" _heuristic_"),
            }
            if !d.via.is_empty() {
                let _ = write!(item, " via {}", code(&d.via.join(" -> ")));
            }
            item
        })
        .collect()
}

fn project_matches(matches: &[CrossProjectMatch]) -> Vec<String> {
    matches
        .iter()
        .map(|m| {
            let kind = match m.contract_kind {
                ContractKind::ApiRoute => "API route",
                ContractKind::Event => "event",
                ContractKind::Table => "database table",
                ContractKind::Test => "test",
            };
            format!("{}: {kind} {}", code(&m.project_id), code(&m.contract_id))
        })
        .collect()
}

/// A code span that `text` can't break out of. Names come from the source being reviewed,
/// which on a public repository anyone can write.
fn code(text: &str) -> String {
    let safe: String = text
        .chars()
        .map(|c| match c {
            '`' => '\'',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    format!("`{safe}`")
}
