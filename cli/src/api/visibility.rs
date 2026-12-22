use super::*;
use crate::git_transport::ScopeRemote;

pub(crate) struct VisibilityClient<'a> {
    pub api: ApiSession<'a>,
    pub target: &'a ScopeRemote,
}

impl VisibilityClient<'_> {
    pub(crate) fn preview(
        &self,
        body: &CreateVisibilityRequest,
    ) -> anyhow::Result<VisibilityPreview> {
        self.api
            .post(routes::repo_visibility_preview(
                &self.target.owner,
                &self.target.repo,
            ))
            .json(body)
            .execute("preview visibility changes")
    }

    pub(crate) fn propose(
        &self,
        body: &CreateVisibilityRequest,
        expected_preview: Option<&str>,
    ) -> anyhow::Result<VisibilityRequestResponse> {
        let request = self.api.post(routes::repo_visibility_requests(
            &self.target.owner,
            &self.target.repo,
        ));
        let request = match expected_preview {
            Some(id) => request.query(&[("expected_preview", id)]),
            None => request,
        };
        request.json(body).execute("request visibility changes")
    }

    pub(crate) fn read(
        &self,
        id: Option<&str>,
        before: Option<&str>,
    ) -> anyhow::Result<VisibilityRequestListResponse> {
        self.api
            .get(routes::repo_visibility_requests(
                &self.target.owner,
                &self.target.repo,
            ))
            .query(&[("id", id), ("before", before)])
            .execute("read visibility requests")
    }

    pub(crate) fn decide(
        &self,
        id: &str,
        approve: bool,
    ) -> anyhow::Result<VisibilityRequestResponse> {
        self.api
            .post(routes::repo_visibility_decision(
                &self.target.owner,
                &self.target.repo,
                id,
            ))
            .json(&DecideVisibilityRequest { approve })
            .execute("decide visibility request")
    }

    pub(crate) fn policy(&self, required: Option<bool>) -> anyhow::Result<VisibilityReviewPolicy> {
        let path = routes::repo_visibility_policy(&self.target.owner, &self.target.repo);
        match required {
            Some(require_independent_review) => self.api.put(path).json(&VisibilityReviewPolicy {
                require_independent_review,
            }),
            None => self.api.get(path),
        }
        .execute("visibility review policy")
    }
}
