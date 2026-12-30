use serde::{Deserialize, Serialize};
use std::{borrow::Borrow, fmt};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ScopePathError {
    #[error("path must be absolute and start with /")]
    RelativePath,
    #[error("path cannot contain empty segments, . or ..")]
    InvalidSegment,
}

pub fn without_hfs_ignored_characters(component: &str) -> String {
    component
        .chars()
        .filter(|character| {
            !matches!(
                character,
                '\u{200c}'..='\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{206a}'..='\u{206f}'
                    | '\u{feff}'
            )
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ScopePath(String);

impl ScopePath {
    pub fn parse(input: impl AsRef<str>) -> Result<Self, ScopePathError> {
        let raw = input.as_ref();
        if !raw.starts_with('/') {
            return Err(ScopePathError::RelativePath);
        }

        let mut parts = Vec::new();
        for part in raw.split('/') {
            if part.is_empty() {
                continue;
            }
            if part == "." || part == ".." {
                return Err(ScopePathError::InvalidSegment);
            }
            parts.push(part);
        }

        if parts.is_empty() {
            Ok(Self("/".to_string()))
        } else {
            Ok(Self(format!("/{}", parts.join("/"))))
        }
    }

    pub(crate) fn is_canonical(path: &str) -> bool {
        path == "/"
            || path
                .strip_prefix('/')
                .is_some_and(|rest| !rest.split('/').any(|part| matches!(part, "" | "." | "..")))
    }

    pub fn root() -> Self {
        Self("/".to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn folders(&self) -> impl Iterator<Item = Self> {
        self.0
            .match_indices('/')
            .filter(|(end, _)| *end > 0)
            .map(|(end, _)| Self(self.0[..end].to_string()))
    }
}

impl Borrow<str> for ScopePath {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for ScopePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
