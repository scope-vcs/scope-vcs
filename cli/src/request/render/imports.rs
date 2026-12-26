use crate::display::terminal_text;
use scope_api_contract::{
    RepositoryDependencyCheckStatus, RepositoryDependencyFindingResponse,
    RepositoryRequestDependencyDiffResponse,
};
use scope_domain::views::Views;

const LISTED_IMPORTS: usize = 20;

pub(in crate::request) fn import_change_lines(
    response: &RepositoryRequestDependencyDiffResponse,
    views: &Views,
) -> Vec<String> {
    if response.status == RepositoryDependencyCheckStatus::Failed {
        return vec![format!(
            "Imports: not checked · {}",
            terminal_text(response.error.as_deref().unwrap_or("try again later"))
        )];
    }
    let Some(diff) = &response.diff else {
        return Vec::new();
    };
    let incomplete = response
        .error
        .as_deref()
        .map(|reason| format!("Imports: incomplete · {}", terminal_text(reason)));
    let mut counts = Vec::new();
    if diff.new_crossing_count > 0 {
        counts.push(format!(
            "{} new broken {}",
            diff.new_crossing_count,
            if diff.new_crossing_count == 1 {
                "import"
            } else {
                "imports"
            }
        ));
    }
    if diff.resolved_crossing_count > 0 {
        counts.push(format!("{} fixed", diff.resolved_crossing_count));
    }
    if counts.is_empty() {
        return incomplete.into_iter().collect();
    }
    let mut lines = incomplete.into_iter().collect::<Vec<_>>();
    lines.push(format!("Imports: {}", counts.join(" · ")));
    let listed = diff.new_crossings.iter().take(LISTED_IMPORTS);
    lines.extend(listed.map(|finding| broken_import_line(finding, views)));
    let unlisted = diff
        .new_crossing_count
        .saturating_sub(diff.new_crossings.len().min(LISTED_IMPORTS));
    if unlisted > 0 {
        lines.push(format!("  and {unlisted} more"));
    }
    lines
}

fn broken_import_line(finding: &RepositoryDependencyFindingResponse, views: &Views) -> String {
    format!(
        "  {} → {} · hidden from {}",
        terminal_text(&finding.source_path),
        terminal_text(&finding.target_path),
        finding
            .exposed_views
            .iter()
            .map(|view| super::view_name(views, view))
            .collect::<Vec<_>>()
            .join(", ")
    )
}
