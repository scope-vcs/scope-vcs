use super::{
    OpenRequestFromAskFacts, OpenRequestFromAskInput, Request, RequestActor, RequestActorRole,
    RequestAsk, RequestAskOrigin, RequestViewer, StartRequestFacts, StartRequestInput,
    SubmitRequestInput, open_request_from_ask, start_request, submit_request,
};
use crate::repository::access::{RepositoryAccess, RepositoryActor};
use crate::views::{ViewDefinition, ViewId, ViewReaders, ViewZones, Views, ZoneId};

pub(crate) fn access(actor: RepositoryActor, view: ViewId, can_push: bool) -> RepositoryAccess {
    RepositoryAccess {
        actor,
        view: Some(view),
        can_push,
        can_change_file_visibility: false,
        can_manage_members: false,
        can_delete_repo: false,
    }
}

static VIEWS: std::sync::LazyLock<Views> = std::sync::LazyLock::new(views_with_agent);
static PUBLIC_ACCESS: std::sync::LazyLock<RepositoryAccess> =
    std::sync::LazyLock::new(|| RepositoryAccess::anonymous(&Views::builtin()));
static OWNER_ACCESS: std::sync::LazyLock<RepositoryAccess> =
    std::sync::LazyLock::new(|| access(RepositoryActor::Owner, ViewId::private(), true));

pub(crate) fn author_actor() -> RequestActor<'static> {
    RequestActor {
        access: &PUBLIC_ACCESS,
        is_invitee: false,
        views: &VIEWS,
    }
}

pub(crate) fn invitee_actor() -> RequestActor<'static> {
    RequestActor {
        is_invitee: true,
        ..author_actor()
    }
}

pub(crate) fn owner_actor() -> RequestActor<'static> {
    RequestActor {
        access: &OWNER_ACCESS,
        is_invitee: false,
        views: &VIEWS,
    }
}

pub(crate) fn owner_viewer(user_id: &'static str) -> RequestViewer<'static> {
    RequestViewer::new(OWNER_ACCESS.clone(), Some(user_id), false)
}

pub(crate) fn public_viewer(user_id: &'static str) -> RequestViewer<'static> {
    RequestViewer::new(PUBLIC_ACCESS.clone(), Some(user_id), false)
}

pub(crate) fn actor_views() -> &'static Views {
    &VIEWS
}

pub(crate) fn agent() -> ViewId {
    ViewId::parse("agent").unwrap()
}

pub(crate) fn agent_zone() -> ZoneId {
    ZoneId::parse("agent").unwrap()
}

pub(crate) fn views_with_agent() -> Views {
    let builtin = Views::builtin();
    let mut zones = builtin.zones().to_vec();
    zones.push(agent_zone());
    let mut definitions = builtin.iter().cloned().collect::<Vec<_>>();
    definitions.push(ViewDefinition {
        id: agent(),
        name: "Agent".into(),
        zones: ViewZones::Some([ZoneId::public(), agent_zone()].into()),
        readers: ViewReaders::Assigned,
    });
    Views::new(zones, definitions).unwrap()
}

pub(crate) fn start_input(author_role: RequestActorRole) -> StartRequestInput {
    StartRequestInput {
        id: "request_1".to_string(),
        repo_id: "owner/repo".to_string(),
        name: "fix-parser".to_string(),
        author_user_id: "author".to_string(),
        title: Some("Fix parser".to_string()),
        author_role,
        author_view: ViewId::public(),
        view: ViewId::public(),
        base: crate::requests::RequestBase::Main {
            review_base_oid: "base".to_string(),
        },
        main_ancestor_oid: "base".to_string(),
        event_id: "event_started".to_string(),
        now_unix: 10,
    }
}

pub(crate) fn submit_input() -> SubmitRequestInput {
    SubmitRequestInput {
        request_id: "request_1".to_string(),
        actor_user_id: "author".to_string(),
        event_id: "event_submitted".to_string(),
        now_unix: 20,
    }
}

pub(crate) fn working_request() -> Request {
    start_request(
        StartRequestFacts::default(),
        start_input(RequestActorRole::Public),
        &Views::builtin(),
    )
    .unwrap()
    .request
}

pub(crate) fn pushed_draft(author_role: RequestActorRole) -> Request {
    let mut request = start_request(
        StartRequestFacts::default(),
        start_input(author_role),
        &Views::builtin(),
    )
    .unwrap()
    .request;
    request.change_mut().unwrap().head_oid = "head".to_string();
    request.change_mut().unwrap().pushed_at_unix = Some(1);
    request.updated_at_unix = 11;
    request
}

pub(crate) fn open_request() -> Request {
    submit_request(
        &pushed_draft(RequestActorRole::Public),
        author_actor(),
        submit_input(),
    )
    .unwrap()
    .request
}

pub(crate) fn asked_request() -> Request {
    open_request_from_ask(
        OpenRequestFromAskFacts::default(),
        OpenRequestFromAskInput {
            id: "request_1".to_string(),
            repo_id: "owner/repo".to_string(),
            title: "Login times out after 30 seconds".to_string(),
            ask: RequestAsk {
                number: 12,
                origin: RequestAskOrigin::GitHubIssue {
                    github_account_id: 7,
                    github_issue_number: 142,
                    source_url: "https://github.com/owner/repo/issues/142".to_string(),
                },
                text_markdown: "Sign-in gives up before the server answers.".to_string(),
                asked_at_unix: 3,
            },
            view: ViewId::public(),
            event_id: "event_started".to_string(),
            now_unix: 10,
        },
        actor_views(),
    )
    .unwrap()
    .request
}
