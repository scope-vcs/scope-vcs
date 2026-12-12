use crate::{
    auth::{
        Viewer,
        scope::{caller_event_source, require_scope_user},
    },
    error::ApiError,
    http::requests::{referenced_request_id, visible_request},
    state::AppState,
};
use axum::{
    extract::{FromRequest, FromRequestParts, Path, Request, rejection::PathRejection},
    http::{HeaderMap, request::Parts},
    response::{IntoResponse, Response},
};
use scope_domain::{
    account::UserAccount,
    repository::access::RepositoryAccessContext,
    requests::{Request as ScopeRequest, RequestViewer},
};
use scope_product_analytics::EventSource;

pub(crate) type RepoPath = Path<(String, String)>;
pub(crate) type RequestPath = Path<(String, String, String)>;
pub(crate) type UserJson<T> = WithBody<ScopeUser, axum::Json<T>>;
pub(crate) type CallerJson<T> = WithBody<ScopeCaller, axum::Json<T>>;
pub(crate) type ActorJson<T> = WithBody<ActorRequest, axum::Json<T>>;

pub(crate) trait Deferred: Sized + Send {
    type Input: Send;

    fn input(
        parts: &mut Parts,
        state: &AppState,
    ) -> impl Future<Output = Result<Self::Input, PathRejection>> + Send;

    fn resolve(
        state: &AppState,
        headers: &HeaderMap,
        input: Self::Input,
    ) -> impl Future<Output = Result<Self, ApiError>> + Send;
}

pub(crate) struct WithBody<A, B>(pub(crate) A, pub(crate) B);

impl<A: Deferred, B: FromRequest<AppState> + Send> FromRequest<AppState> for WithBody<A, B> {
    type Rejection = Response;

    async fn from_request(request: Request, state: &AppState) -> Result<Self, Response> {
        let (mut parts, body) = request.into_parts();
        let input = A::input(&mut parts, state)
            .await
            .map_err(IntoResponse::into_response)?;
        let headers = parts.headers.clone();
        let body = B::from_request(Request::from_parts(parts, body), state)
            .await
            .map_err(IntoResponse::into_response)?;
        let caller = A::resolve(state, &headers, input)
            .await
            .map_err(IntoResponse::into_response)?;
        Ok(Self(caller, body))
    }
}

macro_rules! deferred_parts {
    ($($extractor:ty),+) => {$(
        impl axum::extract::FromRequestParts<$crate::state::AppState> for $extractor {
            type Rejection = axum::response::Response;

            async fn from_request_parts(
                parts: &mut axum::http::request::Parts,
                state: &$crate::state::AppState,
            ) -> Result<Self, Self::Rejection> {
                use $crate::http::extract::Deferred as _;
                use axum::response::IntoResponse as _;
                let input = Self::input(parts, state)
                    .await
                    .map_err(|error| error.into_response())?;
                Self::resolve(state, &parts.headers, input)
                    .await
                    .map_err(|error| error.into_response())
            }
        }
    )+};
}

pub(crate) use deferred_parts;

deferred_parts!(ScopeUser, ScopeCaller, ActorRequest, VisibleRequest);

pub(crate) async fn path<T: serde::de::DeserializeOwned + Send>(
    parts: &mut Parts,
    state: &AppState,
) -> Result<T, PathRejection> {
    Path::<T>::from_request_parts(parts, state)
        .await
        .map(|Path(path)| path)
}

pub(crate) struct ScopeUser(pub(crate) UserAccount);

impl Deferred for ScopeUser {
    type Input = ();

    async fn input(_: &mut Parts, _: &AppState) -> Result<(), PathRejection> {
        Ok(())
    }

    async fn resolve(state: &AppState, headers: &HeaderMap, _: ()) -> Result<Self, ApiError> {
        require_scope_user(state, headers).await.map(Self)
    }
}

pub(crate) struct ScopeCaller {
    pub(crate) user: UserAccount,
    pub(crate) source: EventSource,
}

impl Deferred for ScopeCaller {
    type Input = ();

    async fn input(_: &mut Parts, _: &AppState) -> Result<(), PathRejection> {
        Ok(())
    }

    async fn resolve(state: &AppState, headers: &HeaderMap, _: ()) -> Result<Self, ApiError> {
        Ok(Self {
            user: require_scope_user(state, headers).await?,
            source: caller_event_source(headers),
        })
    }
}

pub(crate) struct ActorRequest {
    pub(crate) owner: String,
    pub(crate) repo_name: String,
    pub(crate) user: UserAccount,
    pub(crate) source: EventSource,
    pub(crate) repo: RepositoryAccessContext,
    pub(crate) request: ScopeRequest,
}

impl ActorRequest {
    pub(crate) async fn load(
        state: &AppState,
        ScopeCaller { user, source }: ScopeCaller,
        (owner, repo_name, request_id): (String, String, String),
    ) -> Result<Self, ApiError> {
        let repo = find_read_access(state, &owner, &repo_name, Some(&user.id)).await?;
        let request_id = referenced_request_id(state, &repo.record.id, &request_id).await?;
        let (request, _) = visible_request(state, &repo, Some(&user.id), &request_id).await?;
        Ok(Self {
            owner,
            repo_name,
            user,
            source,
            repo,
            request,
        })
    }
}

impl ActorRequest {
    pub(crate) async fn snapshot(
        &self,
        state: &AppState,
    ) -> Result<scope_postgres::db::RequestStateSnapshot, ApiError> {
        crate::http::request_state::load(
            state,
            Some(&self.user.id),
            &self.owner,
            &self.repo_name,
            &self.request.id,
        )
        .await
    }
}

impl Deferred for ActorRequest {
    type Input = (String, String, String);

    async fn input(parts: &mut Parts, state: &AppState) -> Result<Self::Input, PathRejection> {
        path(parts, state).await
    }

    async fn resolve(
        state: &AppState,
        headers: &HeaderMap,
        path: Self::Input,
    ) -> Result<Self, ApiError> {
        let caller = ScopeCaller::resolve(state, headers, ()).await?;
        Self::load(state, caller, path).await
    }
}

pub(crate) struct VisibleRequest {
    pub(crate) viewer: Viewer,
    pub(crate) repo: RepositoryAccessContext,
    pub(crate) request: ScopeRequest,
    is_invitee: bool,
}

impl VisibleRequest {
    pub(crate) async fn load(
        state: &AppState,
        viewer: Viewer,
        owner: &str,
        repo_name: &str,
        request_id: &str,
    ) -> Result<Self, ApiError> {
        let repo = find_read_access(state, owner, repo_name, viewer.user_id()).await?;
        let (request, request_viewer) =
            visible_request(state, &repo, viewer.user_id(), request_id).await?;
        let is_invitee = request_viewer.is_invitee;
        Ok(Self {
            viewer,
            repo,
            request,
            is_invitee,
        })
    }

    pub(crate) fn user_id(&self) -> Option<&str> {
        self.viewer.user_id()
    }

    pub(crate) fn request_viewer(&self) -> RequestViewer<'_> {
        RequestViewer::new(self.repo.access.clone(), self.user_id(), self.is_invitee)
    }
}

impl Deferred for VisibleRequest {
    type Input = (String, String, String);

    async fn input(parts: &mut Parts, state: &AppState) -> Result<Self::Input, PathRejection> {
        path(parts, state).await
    }

    async fn resolve(
        state: &AppState,
        headers: &HeaderMap,
        (owner, repo_name, request_id): Self::Input,
    ) -> Result<Self, ApiError> {
        let viewer = Viewer::resolve(state, headers).await?;
        Self::load(state, viewer, &owner, &repo_name, &request_id).await
    }
}

pub(crate) fn paginate<T, C>(
    mut rows: Vec<T>,
    limit: usize,
    cursor: impl FnOnce(&T) -> C,
) -> (Vec<T>, Option<C>) {
    let has_more = rows.len() > limit;
    rows.truncate(limit);
    let next = rows.last().filter(|_| has_more).map(cursor);
    (rows, next)
}

pub(crate) async fn find_read_access(
    state: &AppState,
    owner: &str,
    name: &str,
    viewer_user_id: Option<&str>,
) -> Result<scope_domain::repository::access::RepositoryAccessContext, ApiError> {
    state
        .metadata
        .repositories()
        .repository_read_access(owner, name, viewer_user_id)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("repo {owner}/{name} not found")))
}

pub(crate) async fn require_full_view_member(
    state: &AppState,
    user_id: &str,
    owner: &str,
    name: &str,
) -> Result<scope_domain::repository::access::RepositoryAccessContext, ApiError> {
    let repo = state
        .metadata
        .repositories()
        .repository_access(owner, name, Some(user_id))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("repo {owner}/{name} not found")))?;
    if !repo.access.is_maintainer() {
        find_read_access(state, owner, name, Some(user_id)).await?;
    }
    repo.ensure_member()?;
    repo.ensure_run_reader()?;
    Ok(repo)
}
