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
                policy: encode_json(&repo.policy)?,
            })
        }

        pub(in crate::db) fn try_into_domain(
            self,
            collaboration: RepositoryCollaboration,
        ) -> Result<Repository, PostgresError> {
            let repo_config = decode_json(self.repo_config.clone())?;
            let policy = decode_json::<Policy>(self.policy.clone())?;
            Ok(Repository {
                record: self.into_record()?,
                repo_config,
                policy,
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
