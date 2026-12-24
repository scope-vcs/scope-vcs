use crate::api::{RequestMergeabilityResponse, RequestSummaryResponse};
use crate::display::terminal_text;

pub(super) fn label(mergeability: &RequestMergeabilityResponse) -> String {
    match &mergeability.conflicts {
        Some(conflicts) if conflicts.total == 1 => "conflicts with main in 1 file".to_string(),
        Some(conflicts) => format!("conflicts with main in {} files", conflicts.total),
        None => "conflicts with main".to_string(),
    }
}

fn named_paths(mergeability: &RequestMergeabilityResponse) -> Vec<String> {
    let Some(conflicts) = &mergeability.conflicts else {
        return Vec::new();
    };
    let mut names = conflicts
        .paths
        .iter()
        .map(|path| terminal_text(path.trim_start_matches('/')))
        .collect::<Vec<_>>();
    let unnamed = (conflicts.total as usize).saturating_sub(names.len());
    if unnamed > 0 {
        names.push(format!("and {unnamed} more"));
    }
    names
}

pub(in crate::request) fn conflict_lines(
    mergeability: &RequestMergeabilityResponse,
    request_id: &str,
    can_push: bool,
) -> Vec<String> {
    if mergeability.conflicts.is_none() {
        return Vec::new();
    }
    let mut lines = named_paths(mergeability)
        .into_iter()
        .map(|name| format!("  {name}"))
        .collect::<Vec<_>>();
    if can_push {
        lines.push(format!(
            "Resolve: run `scope request checkout --request {}`, then `scope request restack`.",
            terminal_text(request_id)
        ));
        lines.push(
            "  When it stops, fix the files, stage them, and run `scope request restack --continue` to push the result."
                .to_string(),
        );
    } else {
        lines.push("Someone who can push to this request needs to resolve this.".to_string());
    }
    lines
}

pub(in crate::request) fn conflict_refusal(request: &RequestSummaryResponse) -> Option<String> {
    let mergeability = &request.mergeability;
    mergeability.conflicts.as_ref()?;
    Some(format!(
        "request {} {}: {}. Run scope request checkout --request {}, then scope request restack",
        terminal_text(&request.handle),
        label(mergeability),
        named_paths(mergeability).join(", "),
        terminal_text(&request.id),
    ))
}
