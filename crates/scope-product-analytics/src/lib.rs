use scope_domain::requests::RequestActorRole;
use scope_domain::views::ViewId;
use serde_json::{Map, Value};
use transport::ProductEventContext;

mod transport;
mod types;

pub use transport::ProductAnalytics;
#[cfg(any(test, feature = "test-support"))]
pub use transport::RecordingProductAnalytics;
pub use types::{
    AnalyticsEnvironment, CliArtifactDownload, CliInstaller, CliSessionMethod, EventSource,
    InviteKind, McpProtocolEra, McpToolOutcome, OperationFailureReason, ProductActor,
    ProductOperation, RequestCloseOutcome, RequestMergeMode, RequestRevisionKind,
};

const SCOPE_USER_ID_PREFIX: &str = "scope_usr_";
pub(crate) const SCOPE_SYSTEM_DISTINCT_ID: &str = "scope_system";
const REPOSITORY_INCARNATION_ID_PREFIX: &str = "repoi_";

#[derive(Clone, Debug, PartialEq)]
pub struct ProductEvent {
    name: &'static str,
    distinct_id: String,
    properties: Map<String, Value>,
    source: Option<EventSource>,
}

impl ProductEvent {
    pub fn account_created(actor_user_id: &str) -> Self {
        Self::new("account:user_create", ProductActor::User(actor_user_id))
    }

    pub fn account_deleted(actor_user_id: &str) -> Self {
        Self::new("account:user_delete", ProductActor::User(actor_user_id))
    }

    pub fn repository_deleted(actor_user_id: &str, repository_id: &str) -> Self {
        Self::repository_event("repository:repository_delete", actor_user_id, repository_id)
    }

    pub fn repository_invite_created(
        actor_user_id: &str,
        repository_id: &str,
        kind: InviteKind,
    ) -> Self {
        let mut event =
            Self::repository_event("repository:invite_create", actor_user_id, repository_id);
        event.insert_string("invite_kind", kind.as_str());
        event
    }

    pub fn repository_initialized(actor_user_id: &str, repository_id: &str) -> Self {
        Self::repository_event(
            "repository:repository_initialize",
            actor_user_id,
            repository_id,
        )
        .with_source(EventSource::Git)
    }

    pub fn repository_pushed(actor_user_id: &str, repository_id: &str) -> Self {
        Self::repository_event("repository:push_complete", actor_user_id, repository_id)
            .with_source(EventSource::Git)
    }

    pub fn repository_invite_accepted(actor_user_id: &str, repository_id: &str) -> Self {
        let mut event =
            Self::repository_event("repository:invite_accept", actor_user_id, repository_id);
        event.insert_string("actor_role", "member");
        event
    }

    pub fn cli_session_created(actor_user_id: &str, method: CliSessionMethod) -> Self {
        let mut event = Self::new("cli:session_create", ProductActor::User(actor_user_id))
            .with_source(EventSource::Cli);
        event.insert_string("authentication_method", method.as_str());
        event
    }

    pub fn cli_artifact_downloaded(download: CliArtifactDownload<'_>) -> Self {
        let mut event = Self::new("cli:artifact_download", ProductActor::System)
            .with_source(EventSource::CliDownloads);
        event.insert_string("version", download.version);
        event.insert_string("artifact", download.artifact);
        event.insert_string("target", download.target_triple);
        event.insert_string("os", download.os);
        event.insert_string("arch", download.arch);
        event.insert_string("installer", download.installer.as_str());
        event
    }

    pub fn request_started(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
        stack_depth: u32,
    ) -> Self {
        let mut event = Self::request_event(
            "request:request_start",
            actor_user_id,
            repository_id,
            request_id,
            view,
            actor_role,
        );
        event.insert_stack_depth(stack_depth);
        event
    }

    pub fn request_submitted(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
        stack_depth: u32,
    ) -> Self {
        let mut event = Self::request_event(
            "request:request_submit",
            actor_user_id,
            repository_id,
            request_id,
            view,
            actor_role,
        );
        event.insert_stack_depth(stack_depth);
        event
    }

    pub fn request_merged(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
        merge_mode: RequestMergeMode,
        stack_depth: u32,
    ) -> Self {
        let mut event = Self::request_event(
            "request:request_merge",
            actor_user_id,
            repository_id,
            request_id,
            view,
            actor_role,
        );
        event.insert_string("merge_mode", merge_mode.as_str());
        event.insert_stack_depth(stack_depth);
        event
    }

    pub fn request_revised(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        view: ViewId,
        source: EventSource,
        revision_kind: RequestRevisionKind,
        stack_depth: u32,
    ) -> Self {
        let mut event = Self::new("request:revision_create", ProductActor::User(actor_user_id));
        event.insert_repository_id(repository_id);
        event.insert_string("request_id", request_id);
        event.insert_request_view(view);
        event.insert_string("revision_kind", revision_kind.as_str());
        event.insert_stack_depth(stack_depth);
        event.with_source(source)
    }

    pub fn request_auto_merge_authorized(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
    ) -> Self {
        Self::request_event(
            "request:auto_merge_authorize",
            actor_user_id,
            repository_id,
            request_id,
            view,
            actor_role,
        )
    }

    pub fn request_auto_merge_canceled(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
    ) -> Self {
        Self::request_event(
            "request:auto_merge_cancel",
            actor_user_id,
            repository_id,
            request_id,
            view,
            actor_role,
        )
    }

    pub fn request_auto_merge_stopped(
        repository_id: &str,
        request_id: &str,
        stop_reason: &str,
    ) -> Self {
        let mut event = Self::new("request:auto_merge_stop", ProductActor::System)
            .with_source(EventSource::AutoMerge);
        event.insert_repository_id(repository_id);
        event.insert_string("request_id", request_id);
        event.insert_string("stop_reason", stop_reason);
        event
    }

    pub fn request_rated(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        view: ViewId,
        score: u8,
    ) -> Self {
        let mut event = Self::new("request:rating_create", ProductActor::User(actor_user_id));
        event.insert_repository_id(repository_id);
        event.insert_string("request_id", request_id);
        event.insert_request_view(view);
        event.insert_number("score", score.into());
        event
    }

    pub fn discussion_created(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        discussion_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
        anchored: bool,
    ) -> Self {
        let mut event = Self::discussion_event(
            "discussion:discussion_create",
            actor_user_id,
            repository_id,
            request_id,
            discussion_id,
            view,
            actor_role,
        );
        event.insert_bool("anchored", anchored);
        event
    }

    pub fn discussion_reply_created(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        discussion_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
    ) -> Self {
        Self::discussion_event(
            "discussion:reply_create",
            actor_user_id,
            repository_id,
            request_id,
            discussion_id,
            view,
            actor_role,
        )
    }

    pub fn discussion_resolved(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        discussion_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
    ) -> Self {
        Self::discussion_event(
            "discussion:discussion_resolve",
            actor_user_id,
            repository_id,
            request_id,
            discussion_id,
            view,
            actor_role,
        )
    }

    pub fn request_closed(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
        outcome: RequestCloseOutcome,
    ) -> Self {
        let mut event = Self::request_event(
            "request:request_close",
            actor_user_id,
            repository_id,
            request_id,
            view,
            actor_role,
        );
        event.insert_string("outcome", outcome.as_str());
        event
    }

    pub fn request_reopened(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
    ) -> Self {
        Self::request_event(
            "request:request_reopen",
            actor_user_id,
            repository_id,
            request_id,
            view,
            actor_role,
        )
    }

    pub fn mcp_tool_called(
        actor_user_id: &str,
        tool: &'static str,
        protocol_era: McpProtocolEra,
        outcome: McpToolOutcome,
        duration_ms: u64,
    ) -> Self {
        let mut event = Self::new("mcp:tool_call", ProductActor::User(actor_user_id))
            .with_source(EventSource::Mcp);
        event.insert_string("tool", tool);
        event.insert_string("protocol_era", protocol_era.as_str());
        event.insert_string("outcome", outcome.as_str());
        event.insert_number("duration_ms", duration_ms.into());
        event
    }

    pub fn github_repository_connected(actor_user_id: &str, repository_id: &str) -> Self {
        Self::repository_event("github:repository_connect", actor_user_id, repository_id)
    }

    pub fn github_repository_disconnected(actor_user_id: &str, repository_id: &str) -> Self {
        Self::repository_event("github:repository_disconnect", actor_user_id, repository_id)
    }

    pub fn github_required_checks_updated(
        actor_user_id: &str,
        repository_id: &str,
        check_count: usize,
    ) -> Self {
        let mut event = Self::repository_event(
            "github:required_checks_update",
            actor_user_id,
            repository_id,
        );
        event.insert_number("check_count", check_count.into());
        event
    }

    pub fn github_workflow_run_completed(repository_id: &str, conclusion: &str) -> Self {
        let mut event = Self::new("github:workflow_run_complete", ProductActor::System)
            .with_source(EventSource::GitHub);
        event.insert_repository_id(repository_id);
        event.insert_string("conclusion", conclusion);
        event
    }

    pub fn operation_failed(
        actor: ProductActor<'_>,
        operation: ProductOperation,
        reason: OperationFailureReason,
        duration_ms: u64,
    ) -> Self {
        let mut event = Self::new("operation:failure", actor);
        event.insert_string("operation", operation.as_str());
        event.insert_string("reason", reason.as_str());
        event.insert_number("duration_ms", duration_ms.into());
        event
    }

    pub fn with_repository_id(mut self, repository_id: &str) -> Self {
        self.insert_repository_id(repository_id);
        self
    }

    pub fn with_request_id(mut self, request_id: &str) -> Self {
        self.insert_string("request_id", request_id);
        self
    }

    pub fn with_source(mut self, source: EventSource) -> Self {
        self.source = Some(source);
        self
    }

    fn repository_event(name: &'static str, actor_user_id: &str, repository_id: &str) -> Self {
        let mut event = Self::new(name, ProductActor::User(actor_user_id));
        event.insert_repository_id(repository_id);
        event
    }

    fn request_event(
        name: &'static str,
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
    ) -> Self {
        let mut event = Self::repository_event(name, actor_user_id, repository_id);
        event.insert_string("request_id", request_id);
        event.insert_request_view(view);
        event.insert_string("actor_role", request_actor_role_name(actor_role));
        event
    }

    fn discussion_event(
        name: &'static str,
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        discussion_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
    ) -> Self {
        let mut event = Self::request_event(
            name,
            actor_user_id,
            repository_id,
            request_id,
            view,
            actor_role,
        );
        event.insert_string("discussion_id", discussion_id);
        event
    }

    fn insert_repository_id(&mut self, repository_id: &str) {
        self.insert_string("repository_id", repository_id);
    }

    fn insert_stack_depth(&mut self, stack_depth: u32) {
        self.insert_number("stack_depth", stack_depth.into());
        self.insert_bool("is_stacked", stack_depth > 1);
    }

    fn insert_request_view(&mut self, view: ViewId) {
        self.insert_string("request_audience", view.as_str());
    }

    fn insert_string(&mut self, name: &str, value: &str) {
        self.properties
            .insert(name.to_string(), Value::String(value.to_string()));
    }

    fn insert_bool(&mut self, name: &str, value: bool) {
        self.properties.insert(name.to_string(), Value::Bool(value));
    }

    fn insert_number(&mut self, name: &str, value: serde_json::Number) {
        self.properties
            .insert(name.to_string(), Value::Number(value));
    }

    fn apply_context(&mut self, context: &ProductEventContext) {
        self.insert_string("environment", context.environment.as_str());
        self.insert_string("source", self.source.unwrap_or(context.source).as_str());
        if let Some(release) = context.release.as_deref() {
            self.insert_string("release", release);
        }
    }

    fn has_valid_distinct_id(&self) -> bool {
        is_opaque_id(&self.distinct_id, SCOPE_USER_ID_PREFIX)
            || self.distinct_id == SCOPE_SYSTEM_DISTINCT_ID
    }

    fn has_private_repository_id(&self) -> bool {
        self.properties.get("repository_id").is_none_or(|value| {
            value
                .as_str()
                .is_some_and(|id| is_opaque_id(id, REPOSITORY_INCARNATION_ID_PREFIX))
        })
    }

    fn new(name: &'static str, actor: ProductActor<'_>) -> Self {
        Self {
            name,
            distinct_id: actor.distinct_id().to_string(),
            properties: Map::new(),
            source: None,
        }
    }
}

fn is_opaque_id(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    })
}

fn request_actor_role_name(role: RequestActorRole) -> &'static str {
    match role {
        RequestActorRole::Public => "public",
        RequestActorRole::Member => "member",
        RequestActorRole::Owner => "owner",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn correlated_request_event_contains_only_approved_context() {
        let (analytics, recording) = ProductAnalytics::recording_with_context(
            EventSource::Api,
            AnalyticsEnvironment::Test,
            Some("release_sha"),
        );
        analytics.capture(ProductEvent::request_started(
            "scope_usr_test",
            "repoi_private",
            "req_private",
            ViewId::parse("private").unwrap(),
            RequestActorRole::Owner,
            2,
        ));

        let event = &recording.events()[0];
        assert_eq!(event.name, "request:request_start");
        assert_eq!(event.distinct_id, "scope_usr_test");
        assert_eq!(
            event.properties,
            Map::from_iter([
                ("actor_role".to_string(), Value::String("owner".to_string())),
                ("environment".to_string(), Value::String("test".to_string())),
                ("is_stacked".to_string(), Value::Bool(true)),
                (
                    "release".to_string(),
                    Value::String("release_sha".to_string())
                ),
                (
                    "repository_id".to_string(),
                    Value::String("repoi_private".to_string())
                ),
                (
                    "request_audience".to_string(),
                    Value::String("private".to_string())
                ),
                (
                    "request_id".to_string(),
                    Value::String("req_private".to_string())
                ),
                ("source".to_string(), Value::String("api".to_string())),
                ("stack_depth".to_string(), Value::Number(2.into())),
            ]),
        );
    }

    #[test]
    fn non_scope_distinct_ids_are_rejected_before_the_sink() {
        let (analytics, recording) = ProductAnalytics::recording();
        analytics.capture(ProductEvent::repository_initialized(
            "clerk_user_secret",
            "repoi_test",
        ));

        assert!(recording.events().is_empty());
    }

    #[test]
    fn user_facing_repository_ids_are_rejected_before_the_sink() {
        let (analytics, recording) = ProductAnalytics::recording();
        for repository_id in [
            "owner/private-repo-name",
            "repoi_owner/private-repo",
            "repoi_",
        ] {
            analytics.capture(ProductEvent::repository_initialized(
                "scope_usr_test",
                repository_id,
            ));
        }

        assert!(recording.events().is_empty());
    }
}
