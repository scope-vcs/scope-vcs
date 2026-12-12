pub(crate) use super::base::BaseColumns;
use super::*;
use scope_domain::requests::{
    RequestAsk, RequestAskOrigin, RequestChange, RequestLifecycle, StoredRequest,
};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "scope_requests")]
pub(crate) struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub repo_id: String,
    pub name: Option<String>,
    pub author_user_id: Option<String>,
    pub author_role: String,
    pub audience: String,
    pub is_open_audience: bool,
    pub base_kind: Option<String>,
    pub review_base_oid: Option<String>,
    pub parent_request_id: Option<String>,
    pub parent_revision_id: Option<String>,
    pub parent_head_oid: Option<String>,
    pub base_version: Option<i64>,
    pub stack_status: Option<String>,
    pub stack_depth: Option<i32>,
    pub current_check_evaluation_id: Option<String>,
    pub main_ancestor_oid: Option<String>,
    pub head_oid: Option<String>,
    pub pushed_at_unix: Option<i64>,
    pub title: String,
    pub description_markdown: String,
    pub ask_number: Option<i64>,
    pub asker_user_id: Option<String>,
    pub asker_github_user_id: Option<i64>,
    pub github_issue_number: Option<i64>,
    pub ask_source_url: Option<String>,
    pub ask_text_markdown: Option<String>,
    pub asked_at_unix: Option<i64>,
    pub activity_version: i64,
    pub submitted_at_unix: Option<i64>,
    pub closed_at_unix: Option<i64>,
    pub closed_by_user_id: Option<String>,
    pub close_reason: Option<String>,
    pub close_named_request_id: Option<String>,
    pub merged_at_unix: Option<i64>,
    pub merged_by_user_id: Option<String>,
    pub merged_head_oid: Option<String>,
    pub merged_main_oid: Option<String>,
    pub merged_onto_main_oid: Option<String>,
    pub created_at_unix: i64,
    pub updated_at_unix: i64,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub(crate) enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

#[derive(Clone, Debug, Default, sea_orm::FromQueryResult)]
pub(crate) struct ChangeColumns {
    pub name: Option<String>,
    pub base_kind: Option<String>,
    pub review_base_oid: Option<String>,
    pub parent_request_id: Option<String>,
    pub parent_revision_id: Option<String>,
    pub parent_head_oid: Option<String>,
    pub base_version: Option<i64>,
    pub stack_status: Option<String>,
    pub stack_depth: Option<i32>,
    pub main_ancestor_oid: Option<String>,
    pub head_oid: Option<String>,
    pub pushed_at_unix: Option<i64>,
}

impl ChangeColumns {
    pub(crate) fn from_domain(change: Option<&RequestChange>) -> Result<Self, PostgresError> {
        let Some(change) = change else {
            return Ok(Self::default());
        };
        let base = BaseColumns::from_domain(&change.base);
        Ok(Self {
            name: Some(change.branch_name.clone()),
            base_kind: Some(base.kind),
            review_base_oid: Some(base.review_base_oid),
            parent_request_id: base.parent_request_id,
            parent_revision_id: base.parent_revision_id,
            parent_head_oid: base.parent_head_oid,
            base_version: Some(u64_to_i64(change.base_version, "request base version")?),
            stack_status: Some(encode_enum(change.stack_status)?),
            stack_depth: Some(
                change
                    .stack_depth
                    .try_into()
                    .map_err(PostgresError::internal)?,
            ),
            main_ancestor_oid: Some(change.main_ancestor_oid.clone()),
            head_oid: Some(change.head_oid.clone()),
            pushed_at_unix: optional_u64_to_i64(change.pushed_at_unix, "request push time")?,
        })
    }

    pub(crate) fn try_into_domain(self) -> Result<Option<RequestChange>, PostgresError> {
        match (
            self.name,
            self.base_kind,
            self.review_base_oid,
            self.base_version,
            self.stack_status,
            self.stack_depth,
            self.main_ancestor_oid,
            self.head_oid,
        ) {
            (None, None, None, None, None, None, None, None)
                if self.parent_request_id.is_none()
                    && self.parent_revision_id.is_none()
                    && self.parent_head_oid.is_none()
                    && self.pushed_at_unix.is_none() =>
            {
                Ok(None)
            }
            (
                Some(branch_name),
                Some(kind),
                Some(review_base_oid),
                Some(base_version),
                Some(stack_status),
                Some(stack_depth),
                Some(main_ancestor_oid),
                Some(head_oid),
            ) => Ok(Some(RequestChange {
                branch_name,
                base: BaseColumns {
                    kind,
                    review_base_oid,
                    parent_request_id: self.parent_request_id,
                    parent_revision_id: self.parent_revision_id,
                    parent_head_oid: self.parent_head_oid,
                }
                .try_into_domain()?,
                base_version: i64_to_u64(base_version, "request base version")?,
                stack_status: decode_enum::<RequestStackStatus>(stack_status)?,
                stack_depth: stack_depth.try_into().map_err(PostgresError::internal)?,
                main_ancestor_oid,
                head_oid,
                pushed_at_unix: optional_i64_to_u64(self.pushed_at_unix, "request push time")?,
            })),
            _ => Err(PostgresError::internal_message(
                "request change columns are incomplete",
            )),
        }
    }
}

pub(crate) struct AskColumns {
    pub ask_number: Option<i64>,
    pub asker_user_id: Option<String>,
    pub asker_github_user_id: Option<i64>,
    pub github_issue_number: Option<i64>,
    pub ask_source_url: Option<String>,
    pub ask_text_markdown: Option<String>,
    pub asked_at_unix: Option<i64>,
}

impl AskColumns {
    fn from_domain(ask: Option<&RequestAsk>) -> Result<Self, PostgresError> {
        let mut columns = Self {
            ask_number: ask
                .map(|ask| u64_to_i64(ask.number, "request ask number"))
                .transpose()?,
            asker_user_id: None,
            asker_github_user_id: None,
            github_issue_number: None,
            ask_source_url: None,
            ask_text_markdown: ask.map(|ask| ask.text_markdown.clone()),
            asked_at_unix: ask
                .map(|ask| u64_to_i64(ask.asked_at_unix, "request ask time"))
                .transpose()?,
        };
        match ask.map(|ask| &ask.origin) {
            None => {}
            Some(RequestAskOrigin::Native { asker_user_id }) => {
                columns.asker_user_id = asker_user_id.clone();
            }
            Some(RequestAskOrigin::GitHubIssue {
                github_account_id,
                github_issue_number,
                source_url,
            }) => {
                columns.asker_github_user_id =
                    Some(u64_to_i64(*github_account_id, "GitHub account id")?);
                columns.github_issue_number =
                    Some(u64_to_i64(*github_issue_number, "GitHub issue number")?);
                columns.ask_source_url = Some(source_url.clone());
            }
        }
        Ok(columns)
    }

    pub(crate) fn try_into_domain(self) -> Result<Option<RequestAsk>, PostgresError> {
        let (Some(number), Some(text_markdown), Some(asked_at_unix)) =
            (self.ask_number, self.ask_text_markdown, self.asked_at_unix)
        else {
            return if self.ask_number.is_none()
                && self.asker_user_id.is_none()
                && self.asker_github_user_id.is_none()
                && self.github_issue_number.is_none()
                && self.ask_source_url.is_none()
            {
                Ok(None)
            } else {
                Err(PostgresError::internal_message(
                    "request ask columns are incomplete",
                ))
            };
        };
        let origin = match (
            self.asker_github_user_id,
            self.github_issue_number,
            self.ask_source_url,
        ) {
            (None, None, None) => RequestAskOrigin::Native {
                asker_user_id: self.asker_user_id,
            },
            (Some(account_id), Some(issue_number), Some(source_url))
                if self.asker_user_id.is_none() =>
            {
                RequestAskOrigin::GitHubIssue {
                    github_account_id: i64_to_u64(account_id, "GitHub account id")?,
                    github_issue_number: i64_to_u64(issue_number, "GitHub issue number")?,
                    source_url,
                }
            }
            _ => {
                return Err(PostgresError::internal_message(
                    "request ask origin columns are incomplete",
                ));
            }
        };
        Ok(Some(RequestAsk {
            number: i64_to_u64(number, "request ask number")?,
            origin,
            text_markdown,
            asked_at_unix: i64_to_u64(asked_at_unix, "request ask time")?,
        }))
    }
}

impl Model {
    pub(crate) fn from_domain(
        request: &Request,
        views: &scope_domain::views::Views,
    ) -> Result<Self, PostgresError> {
        Ok(Self {
            is_open_audience: views.is_anyone(&request.view),
            ..Self::saved_columns(request)?
        })
    }

    pub(crate) fn saved_columns(request: &Request) -> Result<Self, PostgresError> {
        request.validate_facts()?;
        let change = ChangeColumns::from_domain(request.change.as_ref())?;
        let ask = AskColumns::from_domain(request.ask.as_ref())?;
        Ok(Self {
            id: request.id.clone(),
            repo_id: request.repo_id.clone(),
            name: change.name,
            author_user_id: request.author_user_id.clone(),
            author_role: encode_enum(request.author_role)?,
            audience: request.view.as_str().to_string(),
            is_open_audience: false,
            base_kind: change.base_kind,
            review_base_oid: change.review_base_oid,
            parent_request_id: change.parent_request_id,
            parent_revision_id: change.parent_revision_id,
            parent_head_oid: change.parent_head_oid,
            base_version: change.base_version,
            stack_status: change.stack_status,
            stack_depth: change.stack_depth,
            current_check_evaluation_id: None,
            main_ancestor_oid: change.main_ancestor_oid,
            head_oid: change.head_oid,
            pushed_at_unix: change.pushed_at_unix,
            title: request.title.clone(),
            description_markdown: request.description_markdown.clone(),
            ask_number: ask.ask_number,
            asker_user_id: ask.asker_user_id,
            asker_github_user_id: ask.asker_github_user_id,
            github_issue_number: ask.github_issue_number,
            ask_source_url: ask.ask_source_url,
            ask_text_markdown: ask.ask_text_markdown,
            asked_at_unix: ask.asked_at_unix,
            activity_version: u64_to_i64(request.activity_version, "request activity version")?,
            submitted_at_unix: optional_u64_to_i64(
                request.submitted_at_unix(),
                "request submission time",
            )?,
            closed_at_unix: optional_u64_to_i64(request.closed_at_unix(), "request close time")?,
            closed_by_user_id: request.closed_by_user_id().map(str::to_string),
            close_reason: request.close_reason().map(encode_enum).transpose()?,
            close_named_request_id: request.close_named_request_id().map(str::to_string),
            merged_at_unix: optional_u64_to_i64(request.merged_at_unix(), "request merge time")?,
            merged_by_user_id: request.merged_by_user_id().map(str::to_string),
            merged_head_oid: request.merged_head_oid().map(str::to_string),
            merged_main_oid: request.merged_main_oid().map(str::to_string),
            merged_onto_main_oid: request.merged_onto_main_oid().map(str::to_string),
            created_at_unix: u64_to_i64(request.created_at_unix, "request creation time")?,
            updated_at_unix: u64_to_i64(request.updated_at_unix, "request update time")?,
        })
    }

    pub(crate) fn try_into_domain(self) -> Result<Request, PostgresError> {
        let change = ChangeColumns {
            name: self.name,
            base_kind: self.base_kind,
            review_base_oid: self.review_base_oid,
            parent_request_id: self.parent_request_id,
            parent_revision_id: self.parent_revision_id,
            parent_head_oid: self.parent_head_oid,
            base_version: self.base_version,
            stack_status: self.stack_status,
            stack_depth: self.stack_depth,
            main_ancestor_oid: self.main_ancestor_oid,
            head_oid: self.head_oid,
            pushed_at_unix: self.pushed_at_unix,
        }
        .try_into_domain()?;
        let ask = AskColumns {
            ask_number: self.ask_number,
            asker_user_id: self.asker_user_id,
            asker_github_user_id: self.asker_github_user_id,
            github_issue_number: self.github_issue_number,
            ask_source_url: self.ask_source_url,
            ask_text_markdown: self.ask_text_markdown,
            asked_at_unix: self.asked_at_unix,
        }
        .try_into_domain()?;
        Ok(Request::restore(StoredRequest {
            id: self.id,
            repo_id: self.repo_id,
            author_user_id: self.author_user_id,
            author_role: decode_enum::<RequestActorRole>(self.author_role)?,
            view: ViewId::parse(&self.audience).map_err(PostgresError::internal)?,
            change,
            title: self.title,
            description_markdown: self.description_markdown,
            ask,
            activity_version: i64_to_u64(self.activity_version, "request activity version")?,
            lifecycle: RequestLifecycle {
                submitted_at_unix: optional_i64_to_u64(
                    self.submitted_at_unix,
                    "request submission time",
                )?,
                closed_at_unix: optional_i64_to_u64(self.closed_at_unix, "request close time")?,
                closed_by_user_id: self.closed_by_user_id,
                close_reason: self.close_reason.map(decode_enum).transpose()?,
                close_named_request_id: self.close_named_request_id,
                merged_at_unix: optional_i64_to_u64(self.merged_at_unix, "request merge time")?,
                merged_by_user_id: self.merged_by_user_id,
                merged_head_oid: self.merged_head_oid,
                merged_main_oid: self.merged_main_oid,
                merged_onto_main_oid: self.merged_onto_main_oid,
            },
            created_at_unix: i64_to_u64(self.created_at_unix, "request creation time")?,
            updated_at_unix: i64_to_u64(self.updated_at_unix, "request update time")?,
        })?)
    }
}
