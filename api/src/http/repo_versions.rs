use crate::{
    auth::viewer::Viewer,
    error::ApiError,
    http::{
        requests::{repo_and_access, visible_request_change},
        responses::{RepoFileContentResponse, RepoFileResponse},
    },
    state::AppState,
};
use scope_domain::{
    policy::ScopePath,
    requests::{Request, RequestRevision},
    views::ViewId,
};
use scope_postgres::db::RepositoryReadPolicy;

pub(crate) enum RepoVersion {
    Request(String),
    Update(String),
}

impl RepoVersion {
    pub(crate) fn select(
        request: Option<String>,
        update: Option<String>,
    ) -> Result<Option<Self>, ApiError> {
        match (request, update) {
            (Some(_), Some(_)) => Err(ApiError::bad_request(
                "request and update cannot be combined",
            )),
            (Some(request), None) => Ok(Some(Self::Request(request))),
            (None, Some(update)) => Ok(Some(Self::Update(update))),
            (None, None) => Ok(None),
        }
    }

    pub(crate) fn update(&self) -> Option<&str> {
        match self {
            Self::Update(update) => Some(update),
            Self::Request(_) => None,
        }
    }
}

pub(crate) struct RepoVersionRead<'a> {
    pub(crate) state: &'a AppState,
    pub(crate) viewer: &'a Viewer,
    pub(crate) owner: &'a str,
    pub(crate) repo: &'a str,
    pub(crate) view: Option<ViewId>,
}

pub(crate) async fn repo_version_files(
    read: RepoVersionRead<'_>,
    request_id: &str,
) -> Result<Vec<RepoFileResponse>, ApiError> {
    let RequestReader {
        repo,
        reader,
        request,
        revision,
    } = request_reader(&read, request_id).await?;
    let reading = (&reader, &request, &revision);
    crate::vcs::request_tree::files(read.state, &repo, reading).await
}

pub(crate) async fn repo_version_file(
    read: RepoVersionRead<'_>,
    request_id: &str,
    path: ScopePath,
) -> Result<RepoFileContentResponse, ApiError> {
    let RequestReader {
        repo,
        reader,
        request,
        revision,
    } = request_reader(&read, request_id).await?;
    let reading = (&reader, &request, &revision);
    crate::vcs::request_tree::file(read.state, &repo, reading, &path).await
}

struct RequestReader {
    repo: RepositoryReadPolicy,
    reader: ViewId,
    request: Request,
    revision: RequestRevision,
}

async fn request_reader(
    read: &RepoVersionRead<'_>,
    request_id: &str,
) -> Result<RequestReader, ApiError> {
    let (repo, viewer_user_id) =
        repo_and_access(read.state, read.viewer, read.owner, read.repo).await?;
    let access = repo.context.access.clone();
    let reader = match read.view.clone() {
        Some(view) => view,
        None => access.required_reader_view()?.clone(),
    };
    if !repo.context.can_read_view(&reader) {
        return Err(ApiError::forbidden("view access required"));
    }
    let (request, _) = visible_request_change(
        read.state,
        &repo.context,
        viewer_user_id.as_deref(),
        request_id,
    )
    .await?;
    let revision = read
        .state
        .metadata
        .requests()
        .latest_request_revision(&request.id)
        .await?
        .ok_or_else(|| ApiError::not_found("request revision not found"))?;
    Ok(RequestReader {
        repo,
        reader,
        request,
        revision,
    })
}
