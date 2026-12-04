use super::{footer_hints, key_to_input, review_body_heights, row_line};
use crate::review::{
    dependencies::DependencySummary,
    state::{ChangeListKind, DependencyPathSide, ReviewMode, ReviewRow},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use scope_domain::{
    dependency_analysis::{DependencyCrossingSeverity, DependencyFinding},
    repo_visibility::ReviewLabel,
    views::{ViewId, ZoneId},
};
use unicode_width::UnicodeWidthStr;

#[test]
fn body_layout_keeps_a_file_row_visible_and_uses_available_space() {
    for (area, summaries, files, expected) in [
        (3, 10, 5, (2, 1)),
        (1, 10, 5, (0, 1)),
        (5, 2, 5, (2, 3)),
        (5, 10, 0, (5, 0)),
    ] {
        assert_eq!(
            review_body_heights(area, summaries, files),
            expected,
            "{area} {summaries} {files}"
        );
    }
}

#[test]
fn tree_rows_use_web_visibility_icons_and_stay_within_terminal_width() {
    let row = |visibility| ReviewRow::TreeNode {
        depth: 1,
        name: "a-very-long-file-name-that-needs-to-be-truncated.rs".to_string(),
        path: "/a-very-long-file-name-that-needs-to-be-truncated.rs".to_string(),
        kind: crate::review::tree::ReviewNodeKind::File,
        expanded: false,
        visibility,
        rule: "inherited /some/very/long/folder/**".to_string(),
        reserved: false,
        change_status: Some("A".to_string()),
    };

    let public_line = row_line(
        &row(ReviewLabel::Zone(
            scope_domain::views::ZoneId::parse("public").unwrap(),
        )),
        false,
        80,
        &crate::repo_config::default_scope_repo_config(),
    )
    .to_string();
    let private_line = row_line(
        &row(ReviewLabel::Zone(
            scope_domain::views::ZoneId::parse("private").unwrap(),
        )),
        false,
        80,
        &crate::repo_config::default_scope_repo_config(),
    )
    .to_string();
    assert!(public_line.contains("🌐 public"), "{public_line}");
    assert!(private_line.contains("🔒 private"), "{private_line}");
    assert!(!public_line.ends_with("  A"), "{public_line}");
    assert_eq!(UnicodeWidthStr::width(public_line.as_str()), 80);
    assert_eq!(UnicodeWidthStr::width(private_line.as_str()), 80);
}

#[test]
fn custom_zone_rows_show_the_shared_icon() {
    let mut config = crate::repo_config::default_scope_repo_config();
    let agent = scope_domain::views::ZoneId::parse("agent").unwrap();
    let mut zones = config.views().zones().to_vec();
    zones.push(agent.clone());
    let mut definitions = config.views().iter().cloned().collect::<Vec<_>>();
    definitions.push(scope_domain::views::ViewDefinition {
        id: scope_domain::views::ViewId::parse("agent").unwrap(),
        name: "Agent".into(),
        zones: scope_domain::views::ViewZones::Some([agent.clone()].into()),
        readers: scope_domain::views::ViewReaders::Assigned,
    });
    config.views = scope_domain::views::Views::new(zones, definitions).unwrap();
    let row = ReviewRow::TreeNode {
        depth: 1,
        name: "main.rs".to_string(),
        path: "/src/main.rs".to_string(),
        kind: crate::review::tree::ReviewNodeKind::File,
        expanded: false,
        visibility: ReviewLabel::Zone(agent),
        rule: "explicit /src/**".to_string(),
        reserved: false,
        change_status: None,
    };

    let line = row_line(&row, false, 80, &config).to_string();

    assert!(line.contains("👥 agent"), "{line}");
}

#[test]
fn change_section_rows_are_compact_and_descriptive() {
    let row = ReviewRow::ChangeSection {
        kind: ChangeListKind::Deleted,
        count: 87,
        expanded: false,
    };
    let line = row_line(
        &row,
        false,
        80,
        &crate::repo_config::default_scope_repo_config(),
    )
    .to_string();

    assert!(line.starts_with("[>] Deleted files (87)"), "{line}");
    assert_eq!(UnicodeWidthStr::width(line.as_str()), 80);
}

#[test]
fn change_rows_escape_control_characters_without_splitting_literal_arrows() {
    let row = ReviewRow::ChangePath {
        kind: ChangeListKind::Added,
        path: " old -> new\t\n\u{1b}[31m.rs".to_string(),
    };
    let line = row_line(
        &row,
        false,
        100,
        &crate::repo_config::default_scope_repo_config(),
    )
    .to_string();
    assert!(line.contains("old -> new\\t\\n\\u{1b}[31m.rs"), "{line:?}");
    assert!(!line.chars().any(char::is_control), "{line:?}");
    assert_eq!(UnicodeWidthStr::width(line.as_str()), 100);
}

#[test]
fn narrow_footer_keeps_required_push_actions_visible() {
    let hints = footer_hints(ReviewMode::Push, 40);
    let text = hints.join(" ");

    assert!(hints.len() > 1, "{hints:?}");
    assert!(
        hints
            .iter()
            .all(|line| UnicodeWidthStr::width(line.as_str()) <= 40)
    );
    for control in [
        "↑↓←→ move",
        "Space toggle",
        "D dependencies",
        "S save",
        "P push",
        "Q cancel",
        "/ filter",
        "? help",
    ] {
        assert!(text.contains(control), "missing {control}: {hints:?}");
    }
}

#[test]
fn dependency_summary_and_pair_fit_narrow_terminals_with_text_labels() {
    let summary = row_line(
        &ReviewRow::DependencySummary(DependencySummary {
            label: "2 files import files some readers can't see".into(),
            meta: Some("Check incomplete".into()),
            expanded: true,
            expandable: true,
            warning: true,
        }),
        false,
        42,
        &crate::repo_config::default_scope_repo_config(),
    )
    .to_string();
    let pair = row_line(
        &ReviewRow::DependencyFinding {
            finding: DependencyFinding {
                source_path: "src/public/long-name.ts".into(),
                target_path: "src/private/secret.ts".into(),
                source_label: ZoneId::parse("public").unwrap(),
                target_label: ZoneId::parse("private").unwrap(),
                exposed_views: vec![ViewId::parse("public").unwrap()],
                severity: DependencyCrossingSeverity::Anyone,
            },
            selected_side: DependencyPathSide::Target,
        },
        true,
        42,
        &crate::repo_config::default_scope_repo_config(),
    )
    .to_string();

    assert!(summary.starts_with("[v] 2 files import"), "{summary}");
    assert!(pair.starts_with("public src/"), "{pair}");
    assert!(pair.contains("private src/"), "{pair}");
    assert!(pair.contains("hidden fro"), "{pair}");
    assert_eq!(UnicodeWidthStr::width(summary.as_str()), 42);
    assert_eq!(UnicodeWidthStr::width(pair.as_str()), 42);
}

#[test]
fn control_c_cancels_while_editing_or_retaining_a_filter() {
    let tree = crate::review::tree::ReviewTree::from_paths(&["src/lib.rs".into()], &[]);
    let mut state = crate::review::state::ReviewState::new(
        tree,
        crate::repo_config::default_scope_repo_config(),
        ReviewMode::Push,
    );
    state.handle_input(crate::review::state::ReviewInput::Filter);

    let control_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let input = key_to_input(&state, control_c).unwrap();
    assert_eq!(input, crate::review::state::ReviewInput::Cancel);
    assert_eq!(
        state.handle_input(input),
        crate::review::state::ReviewStateAction::Cancel
    );

    let mut state = crate::review::state::ReviewState::new(
        crate::review::tree::ReviewTree::from_paths(&["src/lib.rs".into()], &[]),
        crate::repo_config::default_scope_repo_config(),
        ReviewMode::Push,
    );
    state.handle_input(crate::review::state::ReviewInput::Filter);
    state.handle_input(crate::review::state::ReviewInput::Char('s'));
    state.handle_input(crate::review::state::ReviewInput::Escape);
    assert!(!state.editing_filter());
    assert_eq!(state.filter(), "s");
    let input = key_to_input(&state, control_c).unwrap();
    assert_eq!(
        state.handle_input(input),
        crate::review::state::ReviewStateAction::Cancel
    );
}
