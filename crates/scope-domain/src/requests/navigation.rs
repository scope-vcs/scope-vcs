use super::{REQUEST_STACK_MAX_ANCESTORS, RequestBase, RequestStackStatus, RequestState};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestStackNode {
    pub id: String,
    pub handle: String,
    pub title: String,
    pub state: RequestState,
    pub stack_status: RequestStackStatus,
    pub stack_depth: u32,
    pub head_oid: String,
    pub current_revision_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestStackParent {
    Available { request: RequestStackNode },
    Unavailable,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestStackNavigation {
    pub parent: Option<RequestStackParent>,
    pub ancestors: Vec<RequestStackNode>,
    pub ancestors_unavailable: bool,
}

pub fn request_stack_navigation(
    request_id: &str,
    parent_request_id: Option<&str>,
    authorized_ancestors: &BTreeMap<String, (RequestStackNode, RequestBase)>,
) -> RequestStackNavigation {
    let parent = parent_request_id.map(|id| {
        authorized_ancestors
            .get(id)
            .map_or(RequestStackParent::Unavailable, |(request, _)| {
                RequestStackParent::Available {
                    request: request.clone(),
                }
            })
    });
    let mut ancestors = Vec::new();
    let mut seen = BTreeSet::from([request_id.to_string()]);
    let mut next = parent_request_id;
    let mut unavailable = false;
    while let Some(id) = next {
        if ancestors.len() == REQUEST_STACK_MAX_ANCESTORS as usize || !seen.insert(id.to_string()) {
            unavailable = true;
            break;
        }
        let Some((node, base)) = authorized_ancestors.get(id) else {
            unavailable = true;
            break;
        };
        ancestors.push(node.clone());
        next = base.parent_request_id();
    }
    ancestors.reverse();
    RequestStackNavigation {
        parent,
        ancestors,
        ancestors_unavailable: unavailable,
    }
}
