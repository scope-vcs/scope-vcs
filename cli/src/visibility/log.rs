use crate::{
    api::{
        self, HistoryEntryKind, HistoryEntrySummary, HistoryVisibilitySummary,
        VisibilityHistoryPage, api_url, http_client,
    },
    display::terminal_text,
    execution,
    git_repo::GitSnapshot,
    login::session_from_cache_or_browser,
    repository_views::repository_views,
};
use anyhow::Result;
use scope_domain::views::{ViewId, Views};

pub(super) fn run(remote: Option<&str>, before: Option<&str>) -> Result<()> {
    let checkout = crate::context::discover_optional()?
        .map(|repo| GitSnapshot::read(&repo))
        .transpose()?;
    let api_url = api_url()?;
    let target = crate::context::resolve_repository(checkout.as_ref(), &api_url, remote)?;
    let client = http_client(&api_url)?;
    let session = session_from_cache_or_browser(&client, &api_url)?;
    let api = session.api();
    let views = repository_views(&api::get_repo(api, &target.owner, &target.repo)?)?;
    let page = api::visibility_history(api, &target.owner, &target.repo, before)?;
    execution::emit("visibility.log", &page, lines(&page, &views))
}

fn lines(page: &VisibilityHistoryPage, views: &Views) -> Vec<String> {
    let view = ViewId::from(page.view.clone());
    let measured = if &view == views.full() {
        views.anyone().unwrap_or(&view)
    } else {
        &view
    };
    let name = terminal_text(views.display_name(measured));
    let mut lines: Vec<_> = page
        .entries
        .iter()
        .map(|entry| entry_line(entry, &name))
        .collect();
    if lines.is_empty() {
        lines.push("No visibility changes.".into());
    }
    if let Some(cursor) = &page.next_cursor {
        lines.push(format!(
            "More changes: repeat with --before {}",
            terminal_text(cursor)
        ));
    }
    lines
}

fn entry_line(entry: &HistoryEntrySummary, view_name: &str) -> String {
    let mut parts = vec![terminal_text(&entry.source_id)];
    parts.extend(entry.occurred_at_unix.and_then(utc_minute));
    parts.extend(entry.author.as_deref().map(terminal_text));
    let message = entry.message.lines().next().unwrap_or_default();
    parts.push(terminal_text(message.trim()));
    if entry.kind != HistoryEntryKind::VisibilityChange {
        parts.push(summary_label(&entry.visibility_summary, view_name));
    }
    parts.join(" · ")
}

fn summary_label(summary: &HistoryVisibilitySummary, view_name: &str) -> String {
    [
        (summary.entered_count, "entered"),
        (summary.left_count, "left"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, label)| format!("{count} {label} {view_name}"))
    .collect::<Vec<_>>()
    .join(", ")
}

fn utc_minute(unix: i64) -> Option<String> {
    let time = time::OffsetDateTime::from_unix_timestamp(unix).ok()?;
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        time.year(),
        u8::from(time.month()),
        time.day(),
        time.hour(),
        time.minute()
    ))
}
