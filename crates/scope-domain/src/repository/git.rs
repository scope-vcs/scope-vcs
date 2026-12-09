use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const EMPTY_GIT_OID: &str = "0000000000000000000000000000000000000000";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHead {
    pub head_oid: String,
    pub push_sequence: u64,
    pub change_version: u64,
    pub frontier: GitFrontier,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GitFrontier(String);

impl GitFrontier {
    pub fn from_digest(digest: String) -> Self {
        Self(digest)
    }

    pub fn digest(&self) -> &str {
        &self.0
    }
}

impl GitHead {
    pub fn new(head_oid: String, push_sequence: u64, change_version: u64) -> Self {
        #[derive(Serialize)]
        struct CanonicalFrontierIdentity<'a> {
            version: u8,
            head_oid: &'a str,
            push_sequence: u64,
        }
        #[expect(clippy::expect_used)]
        let bytes = serde_json::to_vec(&CanonicalFrontierIdentity {
            version: 2,
            head_oid: &head_oid,
            push_sequence,
        })
        .expect("Git frontier fields always serialize");
        Self {
            head_oid,
            push_sequence,
            change_version,
            frontier: GitFrontier(hex::encode(Sha256::digest(bytes))),
        }
    }

    pub fn frontier(&self) -> GitFrontier {
        self.frontier.clone()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RequestPackScope {
    Full,
    View(crate::views::ViewId),
}

impl RequestPackScope {
    pub fn view(&self) -> Option<&crate::views::ViewId> {
        match self {
            Self::Full => None,
            Self::View(view) => Some(view),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontier_preserves_the_signed_identity_and_ignores_non_git_changes() {
        let head = GitHead::new("a".repeat(40), 1, 7);
        assert_eq!(
            head.frontier.digest(),
            "189efc3e1b3dd4adb49c858cdb3be61d3a0ebafe1d39fa3e9b8a1a9c7461e6e9"
        );
        assert_eq!(
            head.frontier(),
            GitHead::new("a".repeat(40), 1, 8).frontier()
        );
        assert_ne!(
            head.frontier(),
            GitHead::new("a".repeat(40), 2, 8).frontier()
        );
        assert_ne!(
            head.frontier(),
            GitHead::new("b".repeat(40), 1, 7).frontier()
        );
    }

    #[test]
    fn persisted_frontier_is_not_recomputed_when_loading_historic_heads() {
        let stored = serde_json::json!({
            "head_oid": "a".repeat(40),
            "push_sequence": 1,
            "change_version": 7,
            "frontier": "b".repeat(64),
        });
        let head: GitHead = serde_json::from_value(stored.clone()).unwrap();
        assert_eq!(head.frontier.digest(), "b".repeat(64));
        assert_eq!(serde_json::to_value(head).unwrap(), stored);
    }
}
