use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AgentScope {
    Read,
    PublishPresentation,
    PublishHome,
    ReadTheme,
    PublishTheme,
}

impl AgentScope {
    pub const ALL: [Self; 5] = [
        Self::Read,
        Self::PublishPresentation,
        Self::PublishHome,
        Self::ReadTheme,
        Self::PublishTheme,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::PublishPresentation => "presentation:publish",
            Self::PublishHome => "home:publish",
            Self::ReadTheme => "theme:read",
            Self::PublishTheme => "theme:publish",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|scope| scope.key() == key)
    }
}

const AGENT_NAME_MAX_CHARS: usize = 80;

pub fn agent_display_name(untrusted: &str) -> Option<String> {
    let visible = untrusted
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .filter(|character| {
            !matches!(
                character,
                '\u{200b}'..='\u{200f}'
                    | '\u{2028}'..='\u{202e}'
                    | '\u{2060}'..='\u{206f}'
                    | '\u{feff}'
            )
        })
        .collect::<String>();
    let name = visible
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(AGENT_NAME_MAX_CHARS)
        .collect::<String>();
    (!name.is_empty()).then_some(name)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentGrant(BTreeSet<AgentScope>);

impl AgentGrant {
    pub fn from_keys<'a>(keys: impl IntoIterator<Item = &'a str>) -> Self {
        Self(keys.into_iter().filter_map(AgentScope::from_key).collect())
    }

    pub fn allows(&self, scope: AgentScope) -> bool {
        self.0.contains(&scope)
    }
}
