use super::github_accounts::{
    AuthorColumns, author_columns, discussion_author, discussion_resolver, resolver_columns,
};
use super::*;
use crate::db::sql::IntColExt;
use scope_domain::policy::ScopePath;
use scope_domain::requests::{
    CheckCommitBase, Request, RequestActorRole, RequestAttention, RequestAttentionReason,
    RequestAttentionState, RequestBase, RequestCheckEvaluation, RequestClaim, RequestDiffSide,
    RequestDiscussion, RequestDiscussionAnchor, RequestDiscussionLines, RequestDiscussionReadState,
    RequestDiscussionReply, RequestDiscussionStatus, RequestEvent, RequestEventKind,
    RequestEventPayload, RequestInvitee, RequestLineRange, RequestLink, RequestRating,
    RequestRevision, RequestStackStatus,
};
use scope_domain::views::ViewId;

pub(crate) mod request;
use request::BaseColumns;

pub(crate) mod request_claim {
    use super::*;

    define_entity!("scope_request_claims" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub request_id: String,
        pub claimer_user_id: String,
        pub claimed_at_unix: i64,
        pub updated_at_unix: i64,
    });

    impl Model {
        pub(crate) fn from_domain(value: &RequestClaim) -> Result<Self, PostgresError> {
            Ok(Self {
                request_id: value.request_id.clone(),
                claimer_user_id: value.claimer_user_id.clone(),
                claimed_at_unix: value.claimed_at_unix.to_i64("request claim time")?,
                updated_at_unix: value.updated_at_unix.to_i64("request claim update time")?,
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<RequestClaim, PostgresError> {
            Ok(RequestClaim {
                request_id: self.request_id,
                claimer_user_id: self.claimer_user_id,
                claimed_at_unix: self.claimed_at_unix.to_u64("request claim time")?,
                updated_at_unix: self.updated_at_unix.to_u64("request claim update time")?,
            })
        }
    }
}

pub(crate) mod request_attention_state {
    use super::*;

    define_entity!("scope_request_attention_states" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub request_id: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub user_id: String,
        pub state: String,
        pub reason: String,
        pub through_activity_version: i64,
        pub snoozed_until_unix: Option<i64>,
        pub updated_at_unix: i64,
        pub revision: i64,
    });

    impl Model {
        pub(crate) fn from_domain(value: &RequestAttention) -> Result<Self, PostgresError> {
            Ok(Self {
                request_id: value.request_id.clone(),
                user_id: value.user_id.clone(),
                state: encode_enum(value.state)?,
                reason: encode_enum(value.reason)?,
                through_activity_version: value
                    .through_activity_version
                    .to_i64("request attention position")?,
                snoozed_until_unix: value.snoozed_until_unix.to_i64("request snooze time")?,
                updated_at_unix: value.updated_at_unix.to_i64("request attention time")?,
                revision: value.revision.to_i64("request attention revision")?,
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<RequestAttention, PostgresError> {
            Ok(RequestAttention {
                request_id: self.request_id,
                user_id: self.user_id,
                state: decode_enum::<RequestAttentionState>(self.state)?,
                reason: decode_enum::<RequestAttentionReason>(self.reason)?,
                through_activity_version: self
                    .through_activity_version
                    .to_u64("request attention position")?,
                snoozed_until_unix: self.snoozed_until_unix.to_u64("request snooze time")?,
                updated_at_unix: self.updated_at_unix.to_u64("request attention time")?,
                revision: self.revision.to_u64("request attention revision")?,
            })
        }
    }
}

pub(crate) mod request_rating {
    use super::*;

    define_entity!("scope_request_ratings" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub request_id: String,
        pub rater_user_id: String,
        pub subject_user_id: String,
        pub score: i32,
        pub reason: String,
        pub created_at_unix: i64,
    });

    impl Model {
        pub(crate) fn from_domain(rating: &RequestRating) -> Result<Self, PostgresError> {
            Ok(Self {
                id: rating.id.clone(),
                request_id: rating.request_id.clone(),
                rater_user_id: rating.rater_user_id.clone(),
                subject_user_id: rating.subject_user_id.clone(),
                score: i32::from(rating.score),
                reason: rating.reason.clone(),
                created_at_unix: rating
                    .created_at_unix
                    .to_i64("request rating creation time")?,
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<RequestRating, PostgresError> {
            Ok(RequestRating {
                id: self.id,
                request_id: self.request_id,
                rater_user_id: self.rater_user_id,
                subject_user_id: self.subject_user_id,
                score: self.score.try_into().map_err(PostgresError::internal)?,
                reason: self.reason,
                created_at_unix: self
                    .created_at_unix
                    .to_u64("request rating creation time")?,
            })
        }
    }
}

pub(crate) mod request_invitee {
    use super::*;

    define_entity!("scope_request_invitees" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub request_id: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub user_id: String,
        pub invited_by_user_id: Option<String>,
        pub created_at_unix: i64,
    });

    impl Model {
        pub(crate) fn from_domain(invitee: &RequestInvitee) -> Result<Self, PostgresError> {
            Ok(Self {
                request_id: invitee.request_id.clone(),
                user_id: invitee.user_id.clone(),
                invited_by_user_id: invitee.invited_by_user_id.clone(),
                created_at_unix: invitee
                    .created_at_unix
                    .to_i64("request invitee creation time")?,
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<RequestInvitee, PostgresError> {
            Ok(RequestInvitee {
                request_id: self.request_id,
                user_id: self.user_id,
                invited_by_user_id: self.invited_by_user_id,
                created_at_unix: self
                    .created_at_unix
                    .to_u64("request invitee creation time")?,
            })
        }
    }
}

pub(crate) mod request_link {
    use super::*;

    define_entity!("scope_request_links" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub resolving_request_id: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub resolved_request_id: String,
        pub created_at_unix: i64,
    });

    impl Model {
        pub(crate) fn from_domain(link: &RequestLink) -> Result<Self, PostgresError> {
            Ok(Self {
                resolving_request_id: link.resolving_request_id.clone(),
                resolved_request_id: link.resolved_request_id.clone(),
                created_at_unix: link.created_at_unix.to_i64("request link creation time")?,
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<RequestLink, PostgresError> {
            Ok(RequestLink {
                resolving_request_id: self.resolving_request_id,
                resolved_request_id: self.resolved_request_id,
                created_at_unix: self.created_at_unix.to_u64("request link creation time")?,
            })
        }
    }
}

pub(crate) mod request_revision {
    use super::*;

    define_entity!("scope_request_revisions" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub request_id: String,
        pub position: i64,
        pub actor_user_id: Option<String>,
        pub old_head_oid: String,
        pub new_head_oid: String,
        pub base_kind: String,
        pub review_base_oid: String,
        pub base_version: i64,
        pub parent_request_id: Option<String>,
        pub parent_revision_id: Option<String>,
        pub parent_head_oid: Option<String>,
        pub main_ancestor_oid: String,
        pub rewrote_history: bool,
        pub created_at_unix: i64,
    });

    impl Model {
        pub(crate) fn from_domain(value: &RequestRevision) -> Result<Self, PostgresError> {
            let base = BaseColumns::from_domain(&value.base);
            Ok(Self {
                id: value.id.clone(),
                request_id: value.request_id.clone(),
                position: value.position.to_i64("request revision position")?,
                actor_user_id: value.actor_user_id.clone(),
                old_head_oid: value.old_head_oid.clone(),
                new_head_oid: value.new_head_oid.clone(),
                base_kind: base.kind,
                review_base_oid: base.review_base_oid,
                base_version: value.base_version.to_i64("request revision base version")?,
                parent_request_id: base.parent_request_id,
                parent_revision_id: base.parent_revision_id,
                parent_head_oid: base.parent_head_oid,
                main_ancestor_oid: value.main_ancestor_oid.clone(),
                rewrote_history: value.rewrote_history,
                created_at_unix: value
                    .created_at_unix
                    .to_i64("request revision creation time")?,
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<RequestRevision, PostgresError> {
            Ok(RequestRevision {
                id: self.id,
                request_id: self.request_id,
                position: self.position.to_u64("request revision position")?,
                actor_user_id: self.actor_user_id,
                old_head_oid: self.old_head_oid,
                new_head_oid: self.new_head_oid,
                base: BaseColumns {
                    kind: self.base_kind,
                    review_base_oid: self.review_base_oid,
                    parent_request_id: self.parent_request_id,
                    parent_revision_id: self.parent_revision_id,
                    parent_head_oid: self.parent_head_oid,
                }
                .try_into_domain()?,
                base_version: self.base_version.to_u64("request revision base version")?,
                main_ancestor_oid: self.main_ancestor_oid,
                rewrote_history: self.rewrote_history,
                created_at_unix: self
                    .created_at_unix
                    .to_u64("request revision creation time")?,
            })
        }
    }
}

pub(crate) mod request_event {
    use super::*;

    define_entity!("scope_request_events" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub request_id: String,
        pub actor_user_id: Option<String>,
        pub kind: String,
        pub position: i64,
        pub payload: Json,
        pub created_at_unix: i64,
    });

    impl Model {
        pub(crate) fn from_domain(event: &RequestEvent) -> Result<Self, PostgresError> {
            Ok(Self {
                id: event.id.clone(),
                request_id: event.request_id.clone(),
                actor_user_id: event.actor_user_id.clone(),
                kind: encode_enum(event.kind)?,
                position: event.position.to_i64("request event position")?,
                payload: encode_json(&event.payload)?,
                created_at_unix: event
                    .created_at_unix
                    .to_i64("request event creation time")?,
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<RequestEvent, PostgresError> {
            Ok(RequestEvent {
                id: self.id,
                request_id: self.request_id,
                actor_user_id: self.actor_user_id,
                kind: decode_enum::<RequestEventKind>(self.kind)?,
                position: self.position.to_u64("request event position")?,
                payload: decode_json::<RequestEventPayload>(self.payload)?,
                created_at_unix: self.created_at_unix.to_u64("request event creation time")?,
            })
        }
    }
}

pub(crate) mod request_discussion {
    use super::*;

    define_entity!("scope_request_discussions" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub request_id: String,
        pub opened_position: i64,
        pub last_activity_position: i64,
        pub author_user_id: Option<String>,
        pub body_markdown: String,
        pub revision_id: Option<String>,
        pub commit_oid: Option<String>,
        pub path: Option<String>,
        pub line_side: Option<String>,
        pub start_line: Option<i32>,
        pub end_line: Option<i32>,
        pub status: String,
        pub client_discussion_id: String,
        pub created_at_unix: i64,
        pub resolved_at_unix: Option<i64>,
        pub resolved_by_user_id: Option<String>,
        pub author_github_user_id: Option<i64>,
        pub source_url: Option<String>,
        pub resolved_by_github_user_id: Option<i64>,
    });

    impl Model {
        pub(crate) fn from_domain(value: &RequestDiscussion) -> Result<Self, PostgresError> {
            let lines = value.anchor.as_ref().and_then(|anchor| anchor.lines);
            let author = author_columns(&value.author)?;
            let (resolved_by_user_id, resolved_by_github_user_id) =
                resolver_columns(value.resolved_by.as_ref())?;
            Ok(Self {
                id: value.id.clone(),
                request_id: value.request_id.clone(),
                opened_position: value.opened_position.to_i64("discussion opened position")?,
                last_activity_position: value
                    .last_activity_position
                    .to_i64("discussion last activity position")?,
                author_user_id: author.user_id,
                body_markdown: value.body_markdown.clone(),
                revision_id: value
                    .anchor
                    .as_ref()
                    .map(|anchor| anchor.revision_id.clone()),
                commit_oid: value
                    .anchor
                    .as_ref()
                    .and_then(|anchor| anchor.commit_oid.clone()),
                path: value
                    .anchor
                    .as_ref()
                    .and_then(|anchor| anchor.path.as_ref())
                    .map(|path| path.as_str().to_string()),
                line_side: lines.map(|lines| encode_enum(lines.side)).transpose()?,
                start_line: lines
                    .map(|lines| lines.range.start_line().to_i32("discussion start line"))
                    .transpose()?,
                end_line: lines
                    .map(|lines| lines.range.end_line().to_i32("discussion end line"))
                    .transpose()?,
                status: encode_enum(value.status)?,
                client_discussion_id: value.client_discussion_id.clone(),
                created_at_unix: value.created_at_unix.to_i64("discussion creation time")?,
                resolved_at_unix: value
                    .resolved_at_unix
                    .to_i64("discussion resolution time")?,
                resolved_by_user_id,
                author_github_user_id: author.github_user_id,
                source_url: author.source_url,
                resolved_by_github_user_id,
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<RequestDiscussion, PostgresError> {
            let anchor = self
                .revision_id
                .map(|revision_id| -> Result<_, PostgresError> {
                    Ok(RequestDiscussionAnchor {
                        revision_id,
                        commit_oid: self.commit_oid,
                        path: self
                            .path
                            .map(ScopePath::parse)
                            .transpose()
                            .map_err(PostgresError::internal)?,
                        lines: discussion_lines(self.line_side, self.start_line, self.end_line)?,
                    })
                })
                .transpose()?;
            Ok(RequestDiscussion {
                id: self.id,
                request_id: self.request_id,
                opened_position: self.opened_position.to_u64("discussion opened position")?,
                last_activity_position: self
                    .last_activity_position
                    .to_u64("discussion last activity position")?,
                author: discussion_author(AuthorColumns {
                    user_id: self.author_user_id,
                    github_user_id: self.author_github_user_id,
                    source_url: self.source_url,
                })?,
                body_markdown: self.body_markdown,
                anchor,
                status: decode_enum::<RequestDiscussionStatus>(self.status)?,
                client_discussion_id: self.client_discussion_id,
                created_at_unix: self.created_at_unix.to_u64("discussion creation time")?,
                resolved_at_unix: self.resolved_at_unix.to_u64("discussion resolution time")?,
                resolved_by: discussion_resolver(
                    self.resolved_by_user_id,
                    self.resolved_by_github_user_id,
                )?,
            })
        }
    }

    fn discussion_lines(
        side: Option<String>,
        start_line: Option<i32>,
        end_line: Option<i32>,
    ) -> Result<Option<RequestDiscussionLines>, PostgresError> {
        match (side, start_line, end_line) {
            (None, None, None) => Ok(None),
            (Some(side), Some(start_line), Some(end_line)) => Ok(Some(RequestDiscussionLines {
                side: decode_enum::<RequestDiffSide>(side)?,
                range: RequestLineRange::new(
                    start_line.to_u32("discussion start line")?,
                    end_line.to_u32("discussion end line")?,
                )
                .map_err(PostgresError::internal)?,
            })),
            _ => Err(PostgresError::internal_message(
                "request discussion line anchor is incomplete",
            )),
        }
    }
}

pub(crate) mod request_discussion_reply {
    use super::*;

    define_entity!("scope_request_discussion_replies" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub discussion_id: String,
        pub position: i64,
        pub author_user_id: Option<String>,
        pub body_markdown: String,
        pub reply_to_reply_id: Option<String>,
        pub client_reply_id: String,
        pub created_at_unix: i64,
        pub author_github_user_id: Option<i64>,
        pub source_url: Option<String>,
    });

    impl Model {
        pub(crate) fn from_domain(value: &RequestDiscussionReply) -> Result<Self, PostgresError> {
            let author = author_columns(&value.author)?;
            Ok(Self {
                id: value.id.clone(),
                discussion_id: value.discussion_id.clone(),
                position: value.position.to_i64("discussion reply position")?,
                author_user_id: author.user_id,
                body_markdown: value.body_markdown.clone(),
                reply_to_reply_id: value.reply_to_reply_id.clone(),
                client_reply_id: value.client_reply_id.clone(),
                created_at_unix: value
                    .created_at_unix
                    .to_i64("discussion reply creation time")?,
                author_github_user_id: author.github_user_id,
                source_url: author.source_url,
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<RequestDiscussionReply, PostgresError> {
            Ok(RequestDiscussionReply {
                id: self.id,
                discussion_id: self.discussion_id,
                position: self.position.to_u64("discussion reply position")?,
                author: discussion_author(AuthorColumns {
                    user_id: self.author_user_id,
                    github_user_id: self.author_github_user_id,
                    source_url: self.source_url,
                })?,
                body_markdown: self.body_markdown,
                reply_to_reply_id: self.reply_to_reply_id,
                client_reply_id: self.client_reply_id,
                created_at_unix: self
                    .created_at_unix
                    .to_u64("discussion reply creation time")?,
            })
        }
    }
}

pub(crate) mod request_discussion_read_state {
    use super::*;

    define_entity!("scope_request_discussion_read_states" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub discussion_id: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub user_id: String,
        pub read_through_position: i64,
        pub updated_at_unix: i64,
    });

    impl Model {
        pub(crate) fn from_domain(
            value: &RequestDiscussionReadState,
        ) -> Result<Self, PostgresError> {
            Ok(Self {
                discussion_id: value.discussion_id.clone(),
                user_id: value.user_id.clone(),
                read_through_position: value
                    .read_through_position
                    .to_i64("discussion read position")?,
                updated_at_unix: value.updated_at_unix.to_i64("discussion read time")?,
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<RequestDiscussionReadState, PostgresError> {
            Ok(RequestDiscussionReadState {
                discussion_id: self.discussion_id,
                user_id: self.user_id,
                read_through_position: self
                    .read_through_position
                    .to_u64("discussion read position")?,
                updated_at_unix: self.updated_at_unix.to_u64("discussion read time")?,
            })
        }
    }
}

pub(crate) mod request_check_evaluation {
    use super::*;

    define_entity!("scope_request_check_evaluations" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub request_id: String,
        pub revision_id: String,
        pub base_version: i64,
        pub review_base_oid: String,
        pub github_repository_id: Option<i64>,
        pub head_oid: String,
        pub tested_oid: String,
        pub changes_github_workflows: Option<bool>,
        pub changes_build_scripts: Option<bool>,
        pub state: String,
        pub message: Option<String>,
        pub checks: Json,
        pub created_at_unix: i64,
        pub updated_at_unix: i64,
        pub check_private_main_oid: Option<String>,
        pub check_public_base_oid: Option<String>,
    });

    impl Model {
        pub(crate) fn from_domain(value: &RequestCheckEvaluation) -> Result<Self, PostgresError> {
            Ok(Self {
                id: value.id.clone(),
                revision_id: value.revision_id.clone(),
                base_version: value.base_version.to_i64("request check base version")?,
                review_base_oid: value.review_base_oid.clone(),
                github_repository_id: value.github_repository_id.to_i64("GitHub repository id")?,
                request_id: value.request_id.clone(),
                head_oid: value.head_oid.clone(),
                tested_oid: value.tested_oid.clone(),
                changes_github_workflows: value.changes_github_workflows,
                changes_build_scripts: value.changes_build_scripts,
                state: encode_enum(value.state)?,
                message: value.message.clone(),
                checks: encode_json(&value.checks)?,
                created_at_unix: value
                    .created_at_unix
                    .to_i64("request check creation time")?,
                updated_at_unix: value.updated_at_unix.to_i64("request check update time")?,
                check_private_main_oid: value
                    .check_commit_base
                    .as_ref()
                    .map(|base| base.canonical_main_oid.clone()),
                check_public_base_oid: value
                    .check_commit_base
                    .as_ref()
                    .map(|base| base.view_base_oid.clone()),
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<RequestCheckEvaluation, PostgresError> {
            Ok(RequestCheckEvaluation {
                id: self.id,
                revision_id: self.revision_id,
                base_version: self.base_version.to_u64("request check base version")?,
                review_base_oid: self.review_base_oid,
                github_repository_id: self.github_repository_id.to_u64("GitHub repository id")?,
                request_id: self.request_id,
                head_oid: self.head_oid,
                tested_oid: self.tested_oid,
                changes_github_workflows: self.changes_github_workflows,
                changes_build_scripts: self.changes_build_scripts,
                check_commit_base: match (self.check_private_main_oid, self.check_public_base_oid) {
                    (Some(canonical_main_oid), Some(view_base_oid)) => {
                        Some(CheckCommitBase::new(canonical_main_oid, view_base_oid)?)
                    }
                    (None, None) => None,
                    _ => {
                        return Err(PostgresError::internal_message(
                            "request check commit names only one of its bases",
                        ));
                    }
                },
                state: decode_enum(self.state)?,
                message: self.message,
                checks: decode_json(self.checks)?,
                created_at_unix: self.created_at_unix.to_u64("request check creation time")?,
                updated_at_unix: self.updated_at_unix.to_u64("request check update time")?,
            })
        }
    }
}
