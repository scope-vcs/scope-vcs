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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestAudienceCategory {
    Full,
    Public,
    Custom,
}

impl RequestAudienceCategory {
    fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Public => "public",
            Self::Custom => "custom",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RequestChecksApproval<'a> {
    pub actor_user_id: &'a str,
    pub repository_id: &'a str,
    pub request_id: &'a str,
    pub audience: RequestAudienceCategory,
    pub actor_role: RequestActorRole,
    pub wait_seconds: u64,
    pub author_merged_count: u64,
    pub changes_github_workflows: bool,
    pub changes_build_scripts: bool,
    pub conflicted_on_approval: bool,
}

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
        Self::repository_event("repository:invite_create", actor_user_id, repository_id)
            .string("invite_kind", kind.as_str())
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
        Self::repository_event("repository:invite_accept", actor_user_id, repository_id)
            .string("actor_role", "member")
    }

    pub fn cli_session_created(actor_user_id: &str, method: CliSessionMethod) -> Self {
        Self::new("cli:session_create", ProductActor::User(actor_user_id))
            .with_source(EventSource::Cli)
            .string("authentication_method", method.as_str())
    }

    pub fn cli_artifact_downloaded(download: CliArtifactDownload<'_>) -> Self {
        Self::new("cli:artifact_download", ProductActor::System)
            .with_source(EventSource::CliDownloads)
            .string("version", download.version)
            .string("artifact", download.artifact)
            .string("target", download.target_triple)
            .string("os", download.os)
            .string("arch", download.arch)
            .string("installer", download.installer.as_str())
    }

    pub fn request_started(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
        stack_depth: u32,
    ) -> Self {
        Self::request_event(
            "request:request_start",
            actor_user_id,
            repository_id,
            request_id,
            view,
            actor_role,
        )
        .stack_depth(stack_depth)
    }

    pub fn request_submitted(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
        stack_depth: u32,
    ) -> Self {
        Self::request_event(
            "request:request_submit",
            actor_user_id,
            repository_id,
            request_id,
            view,
            actor_role,
        )
        .stack_depth(stack_depth)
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
        Self::request_event(
            "request:request_merge",
            actor_user_id,
            repository_id,
            request_id,
            view,
            actor_role,
        )
        .string("merge_mode", merge_mode.as_str())
        .stack_depth(stack_depth)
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
        Self::new("request:revision_create", ProductActor::User(actor_user_id))
            .with_repository_id(repository_id)
            .with_request_id(request_id)
            .request_view(view)
            .string("revision_kind", revision_kind.as_str())
            .stack_depth(stack_depth)
            .with_source(source)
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
        Self::new("request:auto_merge_stop", ProductActor::System)
            .with_source(EventSource::AutoMerge)
            .with_repository_id(repository_id)
            .with_request_id(request_id)
            .string("stop_reason", stop_reason)
    }

    pub fn request_rated(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        view: ViewId,
        score: u8,
    ) -> Self {
        Self::new("request:rating_create", ProductActor::User(actor_user_id))
            .with_repository_id(repository_id)
            .with_request_id(request_id)
            .request_view(view)
            .number("score", score.into())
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
        Self::request_event(
            "discussion:discussion_create",
            actor_user_id,
            repository_id,
            request_id,
            view,
            actor_role,
        )
        .string("discussion_id", discussion_id)
        .bool("anchored", anchored)
    }

    pub fn discussion_reply_created(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        discussion_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
    ) -> Self {
        Self::request_event(
            "discussion:reply_create",
            actor_user_id,
            repository_id,
            request_id,
            view,
            actor_role,
        )
        .string("discussion_id", discussion_id)
    }

    pub fn discussion_resolved(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        discussion_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
    ) -> Self {
        Self::request_event(
            "discussion:discussion_resolve",
            actor_user_id,
            repository_id,
            request_id,
            view,
            actor_role,
        )
        .string("discussion_id", discussion_id)
    }

    pub fn request_closed(
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
        outcome: RequestCloseOutcome,
    ) -> Self {
        Self::request_event(
            "request:request_close",
            actor_user_id,
            repository_id,
            request_id,
            view,
            actor_role,
        )
        .string("outcome", outcome.as_str())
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
        Self::new("mcp:tool_call", ProductActor::User(actor_user_id))
            .with_source(EventSource::Mcp)
            .string("tool", tool)
            .string("protocol_era", protocol_era.as_str())
            .string("outcome", outcome.as_str())
            .number("duration_ms", duration_ms.into())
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
        Self::repository_event(
            "github:required_checks_update",
            actor_user_id,
            repository_id,
        )
        .number("check_count", check_count.into())
    }

    pub fn github_workflow_run_completed(repository_id: &str, conclusion: &str) -> Self {
        Self::new("github:workflow_run_complete", ProductActor::System)
            .with_source(EventSource::GitHub)
            .with_repository_id(repository_id)
            .string("conclusion", conclusion)
    }

    pub fn request_checks_approved(approval: RequestChecksApproval<'_>) -> Self {
        Self::repository_event(
            "request:checks_approve",
            approval.actor_user_id,
            approval.repository_id,
        )
        .with_request_id(approval.request_id)
        .string("request_audience", approval.audience.as_str())
        .string("actor_role", request_actor_role_name(approval.actor_role))
        .number("wait_seconds", approval.wait_seconds.into())
        .number("author_merged_count", approval.author_merged_count.into())
        .bool("is_repeat_contributor", approval.author_merged_count > 0)
        .bool(
            "changes_github_workflows",
            approval.changes_github_workflows,
        )
        .bool("changes_build_scripts", approval.changes_build_scripts)
        .bool("conflicted_on_approval", approval.conflicted_on_approval)
    }

    pub fn request_checks_settled(
        repository_id: &str,
        request_id: &str,
        outcome: &str,
        tests_check_commit: bool,
        elapsed_seconds: u64,
    ) -> Self {
        Self::new("request:checks_settle", ProductActor::System)
            .with_source(EventSource::GitHub)
            .with_repository_id(repository_id)
            .with_request_id(request_id)
            .string("outcome", outcome)
            .bool("tests_check_commit", tests_check_commit)
            .number("elapsed_seconds", elapsed_seconds.into())
    }

    pub fn operation_failed(
        actor: ProductActor<'_>,
        operation: ProductOperation,
        reason: OperationFailureReason,
        duration_ms: u64,
    ) -> Self {
        Self::new("operation:failure", actor)
            .string("operation", operation.as_str())
            .string("reason", reason.as_str())
            .number("duration_ms", duration_ms.into())
    }

    pub fn with_repository_id(self, repository_id: &str) -> Self {
        self.string("repository_id", repository_id)
    }

    pub fn with_request_id(self, request_id: &str) -> Self {
        self.string("request_id", request_id)
    }

    pub fn with_source(mut self, source: EventSource) -> Self {
        self.source = Some(source);
        self
    }

    fn repository_event(name: &'static str, actor_user_id: &str, repository_id: &str) -> Self {
        Self::new(name, ProductActor::User(actor_user_id)).with_repository_id(repository_id)
    }

    fn request_event(
        name: &'static str,
        actor_user_id: &str,
        repository_id: &str,
        request_id: &str,
        view: ViewId,
        actor_role: RequestActorRole,
    ) -> Self {
        Self::repository_event(name, actor_user_id, repository_id)
            .with_request_id(request_id)
            .request_view(view)
            .string("actor_role", request_actor_role_name(actor_role))
    }

    fn stack_depth(self, stack_depth: u32) -> Self {
        self.number("stack_depth", stack_depth.into())
            .bool("is_stacked", stack_depth > 1)
    }

    fn request_view(self, view: ViewId) -> Self {
        self.string("request_audience", view.as_str())
    }

    fn string(mut self, name: &str, value: &str) -> Self {
        self.insert_string(name, value);
        self
    }

    fn bool(mut self, name: &str, value: bool) -> Self {
        self.properties.insert(name.to_string(), Value::Bool(value));
        self
    }

    fn number(mut self, name: &str, value: serde_json::Number) -> Self {
        self.properties
            .insert(name.to_string(), Value::Number(value));
        self
    }

    fn insert_string(&mut self, name: &str, value: &str) {
        self.properties
            .insert(name.to_string(), Value::String(value.to_string()));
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
    fn check_approval_and_settlement_events_record_opaque_metrics() {
        let (analytics, recording) = ProductAnalytics::recording_with_context(
            EventSource::Api,
            AnalyticsEnvironment::Test,
            None,
        );
        analytics.capture(ProductEvent::request_checks_approved(
            RequestChecksApproval {
                actor_user_id: "scope_usr_reviewer",
                repository_id: "repoi_private",
                request_id: "req_contrib",
                audience: RequestAudienceCategory::Custom,
                actor_role: RequestActorRole::Owner,
                wait_seconds: 45,
                author_merged_count: 2,
                changes_github_workflows: true,
                changes_build_scripts: false,
                conflicted_on_approval: false,
            },
        ));
        analytics.capture(ProductEvent::request_checks_settled(
            "repoi_private",
            "req_contrib",
            "failed",
            true,
            18,
        ));

        let events = recording.events();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].name, "request:checks_approve");
        assert_eq!(
            events[0].properties["request_audience"],
            Value::String("custom".into())
        );
        assert_eq!(
            events[0].properties["wait_seconds"],
            Value::Number(45.into())
        );
        assert_eq!(
            events[0].properties["author_merged_count"],
            Value::Number(2.into())
        );
        assert_eq!(
            events[0].properties["is_repeat_contributor"],
            Value::Bool(true)
        );
        assert_eq!(
            events[0].properties["changes_github_workflows"],
            Value::Bool(true)
        );
        assert_eq!(
            events[0].properties["changes_build_scripts"],
            Value::Bool(false)
        );
        assert_eq!(
            events[0].properties["conflicted_on_approval"],
            Value::Bool(false)
        );
        assert_eq!(events[1].name, "request:checks_settle");
        assert_eq!(
            events[1].properties["outcome"],
            Value::String("failed".into())
        );
        assert_eq!(
            events[1].properties["tests_check_commit"],
            Value::Bool(true)
        );
        assert_eq!(
            events[1].properties["elapsed_seconds"],
            Value::Number(18.into())
        );
    }
}
