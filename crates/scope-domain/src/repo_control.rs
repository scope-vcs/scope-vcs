use crate::policy::{ScopePath, without_hfs_ignored_characters};

pub const ROOT_AGENT_INSTRUCTIONS: &str = "/AGENTS.md";
pub const REPO_CONTROL_ROOT: &str = "/.scope";
pub(crate) const REPO_CONTROL_PREFIX: &str = "/.scope/";
pub(crate) const LEGACY_REPO_RULES_PATH: &str = "/.scope/RULES.md";

pub fn is_repo_control_path(path: &ScopePath) -> bool {
    path.as_str() == REPO_CONTROL_ROOT || path.as_str().starts_with(REPO_CONTROL_PREFIX)
}

pub(crate) fn is_repo_rules_path(path: &ScopePath) -> bool {
    path.as_str() == LEGACY_REPO_RULES_PATH
}

pub fn is_request_protected_path(path: &ScopePath) -> bool {
    is_filesystem_alias_of_repo_control_path(path) || is_agent_context_path(path)
}

fn is_filesystem_alias_of_repo_control_path(path: &ScopePath) -> bool {
    path.as_str()
        .trim_start_matches('/')
        .split('/')
        .next()
        .is_some_and(|root| without_hfs_ignored_characters(root).eq_ignore_ascii_case(".scope"))
}

const AGENT_CONTEXT_SEGMENTS: [&str; 16] = [
    ".codex",
    ".claude",
    ".agents",
    ".cursor",
    ".gemini",
    ".windsurf",
    ".clinerules",
    ".cursorrules",
    ".windsurfrules",
    ".mcp.json",
    "AGENTS.md",
    "AGENTS.override.md",
    "CLAUDE.md",
    "CLAUDE.local.md",
    "GEMINI.md",
    "copilot-instructions.md",
];

const AGENT_CONTEXT_SEGMENT_PAIRS: [(&str, &str); 2] =
    [(".github", "instructions"), (".vscode", "mcp.json")];

fn is_agent_context_path(path: &ScopePath) -> bool {
    let segments: Vec<String> = path
        .as_str()
        .trim_start_matches('/')
        .split('/')
        .map(without_hfs_ignored_characters)
        .collect();
    segments.iter().any(|segment| {
        AGENT_CONTEXT_SEGMENTS
            .iter()
            .any(|protected| segment.eq_ignore_ascii_case(protected))
    }) || segments.windows(2).any(|pair| {
        AGENT_CONTEXT_SEGMENT_PAIRS.iter().any(|(parent, child)| {
            pair[0].eq_ignore_ascii_case(parent) && pair[1].eq_ignore_ascii_case(child)
        })
    })
}

pub(crate) fn is_private_control_path(path: &ScopePath) -> bool {
    is_repo_control_path(path) && !is_repo_rules_path(path)
}

pub(crate) fn is_repo_control_pattern(pattern: &str) -> bool {
    let base = pattern.strip_suffix("/**").unwrap_or(pattern);
    base == "/.scope" || base.starts_with("/.scope/")
}
