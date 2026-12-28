use crate::display::terminal_text;
use scope_api_contract::{ReviewFileContentResponse, ReviewFileDiffResponse};
use scope_vcs::unified_diff;

const CONTEXT_LINES: u32 = 3;
const FILE_HEADER_LINES: usize = 2;
const MAX_COMPARED_LINES: usize = 20_000;

pub(super) fn file_diff_lines(diff: &ReviewFileDiffResponse) -> Vec<String> {
    let path = terminal_text(&diff.path);
    let old_path = diff
        .old_path
        .as_deref()
        .map_or_else(|| path.clone(), terminal_text);
    let mut lines = vec![format!("diff --git a/{old_path} b/{path}")];
    if diff.old_path.is_some() {
        lines.push(format!("rename from {old_path}"));
        lines.push(format!("rename to {path}"));
    }
    if diff.old_mode != diff.new_mode {
        if let Some(mode) = &diff.old_mode {
            lines.push(format!("old mode {}", terminal_text(mode)));
        }
        if let Some(mode) = &diff.new_mode {
            lines.push(format!("new mode {}", terminal_text(mode)));
        }
    }
    let old = text_content(&diff.old_content);
    let new = text_content(&diff.new_content);
    match (old, new) {
        (Some(old), Some(new)) => {
            let old_header = if diff.old_content.is_some() {
                format!("a/{old_path}")
            } else {
                "/dev/null".to_string()
            };
            let new_header = if diff.new_content.is_some() {
                format!("b/{path}")
            } else {
                "/dev/null".to_string()
            };
            if old != new {
                lines.push(format!("--- {old_header}"));
                lines.push(format!("+++ {new_header}"));
                lines.extend(text_hunks(old, new));
            }
        }
        _ => {
            for (side, content) in [("Before", &diff.old_content), ("After", &diff.new_content)] {
                if let Some(ReviewFileContentResponse::Binary { oid, size_bytes }) = content {
                    lines.push(format!(
                        "{side}: binary {} ({size_bytes} bytes)",
                        terminal_text(oid)
                    ));
                }
            }
            match (old, new) {
                (Some(text), None) if !text.is_empty() => {
                    lines.push(format!("--- a/{old_path} (text)"));
                    lines.extend(text_hunks(text, ""));
                }
                (None, Some(text)) if !text.is_empty() => {
                    lines.push(format!("+++ b/{path} (text)"));
                    lines.extend(text_hunks("", text));
                }
                _ => {}
            }
        }
    }
    lines
}

fn text_content(content: &Option<ReviewFileContentResponse>) -> Option<&str> {
    match content {
        None => Some(""),
        Some(ReviewFileContentResponse::Text { text }) => Some(text),
        Some(ReviewFileContentResponse::Binary { .. }) => None,
    }
}

fn text_hunks(old: &str, new: &str) -> Vec<String> {
    let too_long = |text: &str| text.matches('\n').count() > MAX_COMPARED_LINES;
    if too_long(old) || too_long(new) {
        return single_hunk(old, new);
    }
    unified_diff("", Some(old), Some(new), CONTEXT_LINES)
        .split_terminator('\n')
        .skip(FILE_HEADER_LINES)
        .map(terminal_text)
        .collect()
}

fn single_hunk(old: &str, new: &str) -> Vec<String> {
    let old = old.split_inclusive('\n').collect::<Vec<_>>();
    let new = new.split_inclusive('\n').collect::<Vec<_>>();
    let prefix = old
        .iter()
        .zip(&new)
        .take_while(|(left, right)| left == right)
        .count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(left, right)| left == right)
        .count();
    let start = prefix.saturating_sub(3);
    let old_changed_end = old.len() - suffix;
    let new_changed_end = new.len() - suffix;
    let context = suffix.min(3);
    let old_count = old_changed_end + context - start;
    let new_count = new_changed_end + context - start;
    let mut lines = vec![format!(
        "@@ -{},{} +{},{} @@",
        start + usize::from(old_count > 0),
        old_count,
        start + usize::from(new_count > 0),
        new_count
    )];
    append_lines(&mut lines, ' ', &old[start..prefix]);
    append_lines(&mut lines, '-', &old[prefix..old_changed_end]);
    append_lines(&mut lines, '+', &new[prefix..new_changed_end]);
    append_lines(
        &mut lines,
        ' ',
        &old[old_changed_end..old_changed_end + context],
    );
    lines
}

fn append_lines(output: &mut Vec<String>, prefix: char, lines: &[&str]) {
    for line in lines {
        output.push(format!(
            "{prefix}{}",
            terminal_text(line.strip_suffix('\n').unwrap_or(line))
        ));
        if !line.ends_with('\n') {
            output.push("\\ No newline at end of file".to_string());
        }
    }
}
