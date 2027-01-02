use super::super::{
    RepositoryStore,
    github::{connections, main_syncs},
    repo_lifecycle::{CreateRepositoryCommand, create_repository},
};
use crate::error::PostgresError;
use scope_domain::{
    github::{
        connection::{ConnectGitHubRepository, set_github_main_publication},
        run_import::GITHUB_RUN_IMPORT_DEFAULT_COUNT,
    },
    repository::Repository,
    views::ZoneId,
};
use sea_orm::TransactionTrait;

pub struct ImportGitHubRepositoryCommand {
    pub owner_user_id: String,
    pub name: String,
    pub default_zone: ZoneId,
    pub team_view: bool,
    pub preserve_agent_tools: bool,
    pub installation_id: u64,
    pub github_repository_id: u64,
    pub github_full_name: String,
    pub github_private: bool,
    pub acknowledge_public: bool,
    pub keep_in_sync: bool,
    pub now_unix: u64,
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "import_github_repository"))]
    pub async fn import_github_repository<E: From<PostgresError>>(
        &self,
        command: ImportGitHubRepositoryCommand,
        still_reachable: impl AsyncFnOnce() -> Result<bool, E>,
    ) -> Result<Repository, E> {
        let (user_id, now_unix) = (command.owner_user_id, command.now_unix);
        let tx = self.db.begin().await.map_err(PostgresError::internal)?;
        let create = CreateRepositoryCommand {
            owner_user_id: user_id.clone(),
            name: command.name,
            default_zone: command.default_zone,
        };
        let repo = create_repository(&tx, create, command.team_view).await?;
        let connect = ConnectGitHubRepository {
            repository_id: repo.record.id.clone(),
            installation_id: command.installation_id,
            github_repository_id: command.github_repository_id,
            github_full_name: command.github_full_name,
            github_private: command.github_private,
            acknowledge_public: command.acknowledge_public,
            sends_nothing: !command.keep_in_sync,
            run_import_count: if command.keep_in_sync {
                GITHUB_RUN_IMPORT_DEFAULT_COUNT
            } else {
                0
            },
            user_id: user_id.clone(),
            now_unix,
        };
        let (connection, context) = connections::connect(&tx, connect, still_reachable).await?;
        let (access, views) = (&context.access, &context.views);
        if command.keep_in_sync {
            set_github_main_publication(access, views, Some(&connection), true)
                .map_err(PostgresError::from)?;
        }
        let started_by = (&connection, user_id.as_str());
        main_syncs::start(
            &tx,
            &context,
            started_by,
            !command.keep_in_sync,
            Some(command.preserve_agent_tools),
            now_unix,
        )
        .await?;
        tx.commit().await.map_err(PostgresError::internal)?;
        Ok(repo)
    }
}
