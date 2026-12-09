use super::{REQUEST_REF_PREFIX, Request, RequestViewer, canonical_request_ref, request_policy};
use crate::views::{ViewId, Views};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitFetchAsk {
    Advertisement,
    Listing { named_refs: BTreeSet<String> },
    Transfer { wants: Vec<String>, shallow: bool },
}

impl GitFetchAsk {
    pub fn includes(&self, request: &Request, user: Option<&str>, invitee: bool) -> bool {
        let Some(change) = &request.change else {
            return false;
        };
        match self {
            Self::Advertisement => invitee || user.is_some_and(|user| request.is_author(user)),
            Self::Listing { named_refs } => {
                let name = canonical_request_ref(&change.branch_name);
                if invitee || user.is_some_and(|user| request.is_author(user)) {
                    named_refs.is_empty()
                        || named_refs.iter().any(|prefix| name.starts_with(prefix))
                } else {
                    named_refs.contains(&name)
                }
            }
            Self::Transfer { wants, shallow } => *shallow || wants.contains(&change.head_oid),
        }
    }

    pub fn candidates(&self) -> GitFetchCandidates {
        match self {
            Self::Advertisement => GitFetchCandidates::Listing {
                own_name_prefixes: None,
                names: BTreeSet::new(),
            },
            Self::Listing { named_refs } if named_refs.is_empty() => GitFetchCandidates::Listing {
                own_name_prefixes: None,
                names: BTreeSet::new(),
            },
            Self::Listing { named_refs } => {
                let mut own_name_prefixes = Some(BTreeSet::new());
                let mut names = BTreeSet::new();
                for prefix in named_refs {
                    if let Some(name) = prefix.strip_prefix(REQUEST_REF_PREFIX) {
                        names.insert(name.to_string());
                        if let Some(prefixes) = &mut own_name_prefixes {
                            prefixes.insert(name.to_string());
                        }
                    } else if REQUEST_REF_PREFIX.starts_with(prefix.as_str()) {
                        own_name_prefixes = None;
                    }
                }
                GitFetchCandidates::Listing {
                    own_name_prefixes,
                    names,
                }
            }
            Self::Transfer { shallow: true, .. } => GitFetchCandidates::Every,
            Self::Transfer { wants, .. } => GitFetchCandidates::Heads(wants.clone()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitFetchCandidates {
    Every,
    Listing {
        own_name_prefixes: Option<BTreeSet<String>>,
        names: BTreeSet<String>,
    },
    Heads(Vec<String>),
}

impl GitFetchCandidates {
    pub fn admits(&self, request: &Request, own: bool) -> bool {
        let Some(change) = &request.change else {
            return false;
        };
        match self {
            Self::Every => true,
            Self::Listing {
                own_name_prefixes,
                names,
            } => {
                names.contains(&change.branch_name)
                    || own
                        && own_name_prefixes.as_ref().is_none_or(|prefixes| {
                            prefixes
                                .iter()
                                .any(|prefix| change.branch_name.starts_with(prefix.as_str()))
                        })
            }
            Self::Heads(heads) => heads.contains(&change.head_oid),
        }
    }
}

pub fn request_readable_in_git(
    request: &Request,
    viewer: RequestViewer<'_>,
    views: &Views,
    view: &ViewId,
) -> bool {
    request.branch_name().is_some()
        && request_policy(request, viewer, views).change_visible
        && views.may_read_view(view, &request.view)
}
