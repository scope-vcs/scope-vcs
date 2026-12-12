use super::*;
use crate::db::integer_columns::IntColExt;
use scope_domain::github::account::{GitHubAccount, GitHubAccountType};
use scope_domain::requests::{RequestDiscussionAuthor, RequestDiscussionResolver};

pub(crate) mod github_account {
    use super::*;

    define_entity!("scope_github_accounts" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub github_user_id: i64,
        pub login: String,
        pub account_type: String,
        pub avatar_url: Option<String>,
        pub updated_at_unix: i64,
    });

    impl Model {
        pub(crate) fn from_domain(
            value: &GitHubAccount,
            now_unix: u64,
        ) -> Result<Self, PostgresError> {
            Ok(Self {
                github_user_id: value.id.to_i64("GitHub account id")?,
                login: value.login.clone(),
                account_type: encode_enum(value.account_type)?,
                avatar_url: value.avatar_url.clone(),
                updated_at_unix: now_unix.to_i64("GitHub account update time")?,
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<GitHubAccount, PostgresError> {
            GitHubAccount::new(
                self.github_user_id.to_u64("GitHub account id")?,
                self.login,
                decode_enum::<GitHubAccountType>(self.account_type)?,
                self.avatar_url,
            )
            .map_err(PostgresError::internal)
        }
    }
}

pub(crate) struct AuthorColumns {
    pub user_id: Option<String>,
    pub github_user_id: Option<i64>,
    pub source_url: Option<String>,
}

pub(super) fn author_columns(
    author: &RequestDiscussionAuthor,
) -> Result<AuthorColumns, PostgresError> {
    Ok(match author {
        RequestDiscussionAuthor::User(user_id) => AuthorColumns {
            user_id: Some(user_id.clone()),
            github_user_id: None,
            source_url: None,
        },
        RequestDiscussionAuthor::DeletedUser => AuthorColumns {
            user_id: None,
            github_user_id: None,
            source_url: None,
        },
        RequestDiscussionAuthor::GitHub {
            github_account_id,
            source_url,
        } => AuthorColumns {
            user_id: None,
            github_user_id: Some(github_account_id.to_i64("GitHub account id")?),
            source_url: Some(source_url.clone()),
        },
    })
}

pub(crate) fn discussion_author(
    columns: AuthorColumns,
) -> Result<RequestDiscussionAuthor, PostgresError> {
    match columns {
        AuthorColumns {
            user_id: Some(user_id),
            github_user_id: None,
            source_url: None,
        } => Ok(RequestDiscussionAuthor::User(user_id)),
        AuthorColumns {
            user_id: None,
            github_user_id: None,
            source_url: None,
        } => Ok(RequestDiscussionAuthor::DeletedUser),
        AuthorColumns {
            user_id: None,
            github_user_id: Some(github_user_id),
            source_url: Some(source_url),
        } => Ok(RequestDiscussionAuthor::GitHub {
            github_account_id: github_user_id.to_u64("GitHub account id")?,
            source_url,
        }),
        _ => Err(PostgresError::internal_message(
            "request discussion author columns disagree",
        )),
    }
}

pub(super) fn resolver_columns(
    resolver: Option<&RequestDiscussionResolver>,
) -> Result<(Option<String>, Option<i64>), PostgresError> {
    Ok(match resolver {
        None => (None, None),
        Some(RequestDiscussionResolver::User(user_id)) => (Some(user_id.clone()), None),
        Some(RequestDiscussionResolver::GitHub(github_account_id)) => {
            (None, Some(github_account_id.to_i64("GitHub account id")?))
        }
    })
}

pub(super) fn discussion_resolver(
    user_id: Option<String>,
    github_user_id: Option<i64>,
) -> Result<Option<RequestDiscussionResolver>, PostgresError> {
    match (user_id, github_user_id) {
        (None, None) => Ok(None),
        (Some(user_id), None) => Ok(Some(RequestDiscussionResolver::User(user_id))),
        (None, Some(github_user_id)) => Ok(Some(RequestDiscussionResolver::GitHub(
            github_user_id.to_u64("GitHub account id")?,
        ))),
        (Some(_), Some(_)) => Err(PostgresError::internal_message(
            "request discussion resolver columns disagree",
        )),
    }
}
