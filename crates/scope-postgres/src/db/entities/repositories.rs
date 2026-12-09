use super::*;

pub(crate) mod repository {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "scope_repositories")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub incarnation_id: String,
        pub owner_handle: String,
        pub name: String,
        pub owner_user_id: String,
        pub description: Option<String>,
        pub website_url: Option<String>,
        pub publication_state: String,
        pub vcs_backend: String,
        pub change_version: i64,
        pub content_version: i64,
        pub repo_config: Json,
        pub policy: Json,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}

    impl Model {
        pub(crate) fn from_domain(repo: &Repository) -> Result<Self, PostgresError> {
            Ok(Self {
                id: repo.record.id.clone(),
                incarnation_id: repo.record.incarnation_id.clone(),
                owner_handle: repo.record.owner_handle.clone(),
                name: repo.record.name.clone(),
                owner_user_id: repo.record.owner_user_id.clone(),
                description: repo.record.description.clone(),
                website_url: repo.record.website_url.clone(),
                publication_state: encode_enum(repo.record.lifecycle_state)?,
                vcs_backend: encode_enum(repo.record.vcs_backend)?,
                change_version: u64_to_i64(
                    repo.record.change_version,
                    "repository change version",
                )?,
                content_version: u64_to_i64(
                    repo.record.content_version,
                    "repository content version",
                )?,
                repo_config: encode_json(&repo.repo_config)?,
                policy: encode_json(&crate::db::history_rows::policy_without_file_rules(
                    &repo.policy,
                    &repo.live_files,
                ))?,
            })
        }

        pub(in crate::db) fn try_into_domain(
            self,
            facts: RepositoryFacts,
            collaboration: RepositoryCollaboration,
            history: crate::db::history_rows::RepositoryHistory,
        ) -> Result<Repository, PostgresError> {
            let repo_config = decode_json(self.repo_config.clone())?;
            let policy =
                decode_json::<Policy>(self.policy.clone())?.join_rules(history.live_files.rules);
            Ok(Repository {
                record: self.into_record()?,
                repo_config,
                first_push_token: facts.first_push_token,
                git_push_token: facts.git_push_token,
                policy,
                graph: history.graph,
                visibility_change_sets: history.visibility_change_sets,
                live_files: history.live_files.files,
                git_head: facts.git_head,
                collaboration,
            })
        }

        fn into_record(self) -> Result<RepoRecord, PostgresError> {
            Ok(RepoRecord {
                lifecycle_state: decode_enum::<RepoLifecycleState>(self.publication_state)?,
                vcs_backend: decode_enum(self.vcs_backend)?,
                change_version: i64_to_u64(self.change_version, "repository change version")?,
                content_version: i64_to_u64(self.content_version, "repository content version")?,
                id: self.id,
                incarnation_id: self.incarnation_id,
                owner_handle: self.owner_handle,
                name: self.name,
                owner_user_id: self.owner_user_id,
                description: self.description,
                website_url: self.website_url,
            })
        }
    }
}

pub(crate) mod repository_first_push_token {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "scope_repository_first_push_tokens")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub repo_id: String,
        pub token_hash: String,
        pub owner_user_id: String,
        pub created_at_unix: i64,
        pub expires_at_unix: i64,
        pub used_at_unix: Option<i64>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}

    impl Model {
        pub(crate) fn from_domain(
            repo_id: &str,
            token: &FirstPushToken,
        ) -> Result<Self, PostgresError> {
            Ok(Self {
                repo_id: repo_id.to_string(),
                token_hash: token.token_hash.clone(),
                owner_user_id: token.owner_user_id.clone(),
                created_at_unix: u64_to_i64(
                    token.created_at_unix,
                    "first-push token creation time",
                )?,
                expires_at_unix: u64_to_i64(token.expires_at_unix, "first-push token expiry time")?,
                used_at_unix: optional_u64_to_i64(token.used_at_unix, "first-push token use time")?,
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<FirstPushToken, PostgresError> {
            Ok(FirstPushToken {
                token_hash: self.token_hash,
                secret: None,
                owner_user_id: self.owner_user_id,
                created_at_unix: i64_to_u64(
                    self.created_at_unix,
                    "first-push token creation time",
                )?,
                expires_at_unix: i64_to_u64(self.expires_at_unix, "first-push token expiry time")?,
                used_at_unix: optional_i64_to_u64(self.used_at_unix, "first-push token use time")?,
            })
        }
    }
}
pub(crate) mod repository_git_push_token {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "scope_repository_git_push_tokens")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub repo_id: String,
        pub token_hash: String,
        pub owner_user_id: String,
        pub created_at_unix: i64,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}

    impl Model {
        pub(crate) fn from_domain(
            repo_id: &str,
            token: &GitPushToken,
        ) -> Result<Self, PostgresError> {
            Ok(Self {
                repo_id: repo_id.to_string(),
                token_hash: token.token_hash.clone(),
                owner_user_id: token.owner_user_id.clone(),
                created_at_unix: u64_to_i64(token.created_at_unix, "Git push token creation time")?,
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<GitPushToken, PostgresError> {
            Ok(GitPushToken {
                token_hash: self.token_hash,
                owner_user_id: self.owner_user_id,
                created_at_unix: i64_to_u64(self.created_at_unix, "Git push token creation time")?,
            })
        }
    }
}
pub(crate) mod git_head {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "scope_git_heads")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub repo_id: String,
        pub head_oid: String,
        pub push_sequence: i64,
        pub change_version: i64,
        pub frontier_digest: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}

    impl Model {
        pub(crate) fn from_domain(repo_id: &str, head: &GitHead) -> Result<Self, PostgresError> {
            Ok(Self {
                repo_id: repo_id.to_string(),
                head_oid: head.head_oid.clone(),
                push_sequence: u64_to_i64(head.push_sequence, "Git push sequence")?,
                change_version: u64_to_i64(head.change_version, "Git head change version")?,
                frontier_digest: head.frontier.digest().to_string(),
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<GitHead, PostgresError> {
            Ok(GitHead {
                head_oid: self.head_oid,
                push_sequence: i64_to_u64(self.push_sequence, "Git push sequence")?,
                change_version: i64_to_u64(self.change_version, "Git head change version")?,
                frontier: scope_domain::repository::git::GitFrontier::from_digest(
                    self.frontier_digest,
                ),
            })
        }
    }
}
