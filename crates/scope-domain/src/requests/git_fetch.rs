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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        repository::access::RepositoryActor,
        requests::fixtures::{access, open_request, working_request},
    };

    #[test]
    fn listings_offer_own_requests_under_asked_prefixes_and_transfers_only_wanted_heads() {
        let request = open_request();
        let branch_name = request.branch_name().unwrap();
        let named = GitFetchAsk::Listing {
            named_refs: [canonical_request_ref(branch_name)].into(),
        };
        let wanted = GitFetchAsk::Transfer {
            wants: vec![request.head_oid().unwrap().to_string()],
            shallow: false,
        };
        let other_ref = GitFetchAsk::Listing {
            named_refs: ["refs/heads/".to_string(), "refs/heads/other".to_string()].into(),
        };
        let other_want = GitFetchAsk::Transfer {
            wants: vec!["other".to_string()],
            shallow: false,
        };
        let shallow = GitFetchAsk::Transfer {
            wants: vec!["other".to_string()],
            shallow: true,
        };
        let unrelated_prefix = GitFetchAsk::Listing {
            named_refs: ["refs/heads/other".to_string(), "refs/tags/".to_string()].into(),
        };
        let partial_prefix = GitFetchAsk::Listing {
            named_refs: [canonical_request_ref(&branch_name[..branch_name.len() - 1])].into(),
        };
        for (ask, user, invitee, expected) in [
            (&GitFetchAsk::Advertisement, Some("author"), false, true),
            (&GitFetchAsk::Advertisement, Some("reader"), true, true),
            (&GitFetchAsk::Advertisement, Some("reader"), false, false),
            (&GitFetchAsk::Advertisement, None, false, false),
            (&other_ref, Some("author"), false, true),
            (&other_ref, Some("reader"), true, true),
            (&other_ref, Some("reader"), false, false),
            (&unrelated_prefix, Some("author"), false, false),
            (&unrelated_prefix, Some("reader"), true, false),
            (&partial_prefix, Some("author"), false, true),
            (&partial_prefix, Some("reader"), false, false),
            (&other_want, Some("author"), false, false),
            (&other_want, Some("reader"), true, false),
            (&other_want, Some("reader"), false, false),
            (&named, None, false, true),
            (&wanted, Some("reader"), false, true),
            (&wanted, Some("author"), false, true),
            (&shallow, Some("reader"), false, true),
        ] {
            assert_eq!(
                ask.includes(&request, user, invitee),
                expected,
                "{ask:?} {user:?} {invitee}"
            );
        }
    }

    #[test]
    fn candidates_admit_every_request_a_fetch_includes() {
        let request = open_request();
        let name = canonical_request_ref(request.branch_name().unwrap());
        let asks = [
            GitFetchAsk::Advertisement,
            GitFetchAsk::Listing {
                named_refs: BTreeSet::new(),
            },
            GitFetchAsk::Listing {
                named_refs: [name.clone()].into(),
            },
            GitFetchAsk::Listing {
                named_refs: [name[..name.len() - 2].to_string()].into(),
            },
            GitFetchAsk::Listing {
                named_refs: ["refs/".to_string(), "refs/tags/".to_string()].into(),
            },
            GitFetchAsk::Listing {
                named_refs: ["refs/heads/".to_string()].into(),
            },
            GitFetchAsk::Listing {
                named_refs: ["refs/heads/other".to_string(), "refs/tags/".to_string()].into(),
            },
            GitFetchAsk::Listing {
                named_refs: ["refs/heads/other".to_string(), "refs/remotes/".to_string()].into(),
            },
            GitFetchAsk::Transfer {
                wants: vec![request.change().unwrap().head_oid.clone()],
                shallow: false,
            },
            GitFetchAsk::Transfer {
                wants: vec!["other".to_string()],
                shallow: false,
            },
            GitFetchAsk::Transfer {
                wants: vec!["other".to_string()],
                shallow: true,
            },
        ];
        let mut narrowed = 0;
        for ask in &asks {
            for (user, invitee, own) in [
                (Some("author"), false, true),
                (Some("reader"), true, true),
                (Some("reader"), false, false),
                (None, false, false),
            ] {
                let admitted = ask.candidates().admits(&request, own);
                assert!(
                    admitted || !ask.includes(&request, user, invitee),
                    "{ask:?} {user:?} {invitee}"
                );
                narrowed += usize::from(!admitted);
            }
        }
        assert!(narrowed > 0);
    }

    #[test]
    fn a_draft_parent_is_readable_only_with_current_author_or_invitee_access() {
        let request = working_request();
        let views = Views::builtin();
        for (user, invitee, expected) in [
            (None, false, false),
            (Some("reader"), false, false),
            (Some("reader"), true, true),
            (Some("author"), false, true),
        ] {
            let viewer = RequestViewer::new(
                access(RepositoryActor::Public, ViewId::public(), false),
                user,
                invitee,
            );
            assert_eq!(
                request_readable_in_git(&request, viewer, &views, &ViewId::public()),
                expected
            );
        }
    }
}
