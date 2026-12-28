use super::{RequestStartArgs, change::request_change, local::explicit_request_id};
use crate::{
    api::{ApiSession, RequestTarget, get_request},
    error::CliError,
};
use scope_api_contract::{
    RequestBase, RequestSourceInput, RequestState, StartRequestRequest, ViewId,
};

pub(super) struct Alternative {
    id: String,
    pub(super) view: ViewId,
    pub(super) base: RequestBase,
    sources: Vec<RequestSourceInput>,
}

impl RequestStartArgs {
    pub(super) fn alternative(
        &self,
        api: ApiSession<'_>,
        owner: &str,
        repo: &str,
    ) -> anyhow::Result<Option<Alternative>> {
        let Some(reference) = &self.alternative_to else {
            return Ok(None);
        };
        let id = explicit_request_id(api, owner, repo, reference.trim())?
            .ok_or_else(|| CliError::usage(format!("request {reference} not found")))?;
        let detail = get_request(
            api,
            RequestTarget {
                owner,
                repo,
                request_id: &id,
            },
        )?;
        let request = detail.request;
        if request.state != RequestState::Open {
            return Err(CliError::usage("--alternative-to requires an open request").into());
        }
        let change = request_change(&request)?;
        let links = detail.links;
        let revision = links.revision_id.ok_or_else(|| CliError::conflict(
            "Scope did not report a current revision for this request. Check that the server supports alternatives.",
        ))?;
        let mut sources = Vec::new();
        for source in &self.derived_from {
            let source = source.trim();
            if source == id || source == request.handle || source == change.branch_name {
                sources.push(RequestSourceInput {
                    request_id: id.clone(),
                    revision_id: revision.clone(),
                });
                continue;
            }
            let linked = links
                .alternatives
                .iter()
                .find(|a| {
                    (a.id == source || a.handle == source) && a.state == Some(RequestState::Open)
                })
                .ok_or_else(|| {
                    CliError::usage(format!(
                        "{source} is not an open approach to {}. Use its request handle or ID.",
                        request.handle
                    ))
                })?;
            sources.push(RequestSourceInput {
                request_id: linked.id.clone(),
                revision_id: linked.revision_id.clone().ok_or_else(|| {
                    CliError::conflict(format!("{source} has no visible revision"))
                })?,
            });
        }
        Ok(Some(Alternative {
            id,
            base: change.base.clone(),
            view: request.view,
            sources,
        }))
    }

    pub(super) fn start_input(
        &self,
        name: String,
        view: ViewId,
        base: Option<RequestBase>,
        alternative: Option<Alternative>,
    ) -> StartRequestRequest {
        let (alternative_to, derived_from, base) = match alternative {
            Some(approach) => (
                Some(approach.id),
                approach.sources,
                base.or(Some(approach.base)),
            ),
            None => (None, Vec::new(), base),
        };
        StartRequestRequest {
            name,
            view,
            base,
            title: self.title.clone(),
            resolves: self.resolves.clone(),
            alternative_to,
            derived_from,
            description_markdown: None,
        }
    }
}
