use super::GitHubApp;
use super::client::{
    GitHubRepository, INSTALLATION_TOKEN_ROUTE, Id, MAX_LIST_PAGES, PAGE_SIZE, numbered_pages,
    read_answer, send, send_raw,
};
use crate::error::ApiError;
use futures_util::future::try_join_all;
use reqwest::{Method, StatusCode};
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PushableRepository {
    pub(crate) installation_id: u64,
    pub(crate) repository: GitHubRepository,
}

#[derive(Deserialize)]
struct InstallationsPage {
    installations: Vec<Id>,
}

#[derive(Deserialize)]
struct RepositoriesPage {
    total_count: usize,
    repositories: Vec<GitHubRepository>,
}

#[derive(Deserialize)]
struct LimitedAccess {
    repositories: Vec<GitHubRepository>,
}

#[derive(Deserialize)]
struct RootTree {
    truncated: bool,
    tree: Vec<TreeEntry>,
}

#[derive(Deserialize)]
struct TreeEntry {
    path: String,
    #[serde(rename = "type")]
    kind: String,
}

impl GitHubApp {
    pub(crate) async fn import_paths(
        &self,
        installation_id: u64,
        repository_id: u64,
    ) -> Option<Vec<String>> {
        let lookup = async {
            self.installation_get::<RootTree>(
                installation_id,
                &format!("/repositories/{repository_id}/git/trees/main"),
                "/repositories/{repository_id}/git/trees/main",
            )
            .await
        };
        let root = tokio::time::timeout(std::time::Duration::from_secs(3), lookup)
            .await
            .ok()?
            .ok()??;
        if root.truncated || root.tree.len() > 10_000 {
            return None;
        }
        let mut paths = Vec::new();
        for entry in root.tree {
            if entry.path.is_empty() || entry.path.contains('/') || entry.path.contains('*') {
                continue;
            }
            match entry.kind.as_str() {
                "tree" => paths.push(format!("/{}/**", entry.path)),
                "blob" => paths.push(format!("/{}", entry.path)),
                _ => continue,
            }
        }
        Some(paths)
    }

    pub(crate) async fn user_pushable_repositories(
        &self,
        user_token: &str,
    ) -> Result<Vec<PushableRepository>, ApiError> {
        let installations = self
            .pages::<InstallationsPage, _>(
                user_token,
                "/user/installations",
                "/user/installations",
                |page| page.installations,
            )
            .await?
            .unwrap_or_default();
        let mut pushable = Vec::new();
        for installation in installations {
            let repositories = self.user_repositories(user_token, installation.id).await?;
            pushable.extend(
                repositories
                    .into_iter()
                    .filter(GitHubRepository::user_can_push)
                    .map(|repository| PushableRepository {
                        installation_id: installation.id,
                        repository,
                    }),
            );
        }
        Ok(pushable)
    }

    async fn user_repositories(
        &self,
        user_token: &str,
        installation_id: u64,
    ) -> Result<Vec<GitHubRepository>, ApiError> {
        let page = |number: usize| {
            let path = format!(
                "/user/installations/{installation_id}/repositories?per_page={PAGE_SIZE}&page={number}"
            );
            let request = self.request(Method::GET, &path).bearer_auth(user_token);
            send::<RepositoriesPage>(
                request,
                "/user/installations/{installation_id}/repositories",
            )
        };
        let Some(first) = page(1).await? else {
            return Ok(Vec::new());
        };
        let last = first.total_count.div_ceil(PAGE_SIZE).min(MAX_LIST_PAGES);
        let rest = try_join_all((2..=last).map(page)).await?;
        let mut fetched = std::iter::once(Some(first)).chain(rest);
        let listed = numbered_pages(|number| {
            let ready = fetched.next();
            async move {
                let answer = match ready {
                    Some(answer) => answer,
                    None => page(number).await?,
                };
                Ok::<_, ApiError>(answer.map(|page| page.repositories))
            }
        })
        .await?;
        Ok(listed.map(|(all, _)| all).unwrap_or_default())
    }

    pub(crate) async fn installation_repository(
        &self,
        installation_id: u64,
        repository_id: u64,
    ) -> Result<Option<GitHubRepository>, ApiError> {
        self.rate_limit_pauses.check(installation_id)?;
        let request = self
            .token_request(installation_id)?
            .json(&serde_json::json!({ "repository_ids": [repository_id] }));
        let limited = async {
            let response = send_raw(request, INSTALLATION_TOKEN_ROUTE).await?;
            if response.status() == StatusCode::UNPROCESSABLE_ENTITY {
                return Ok(None);
            }
            read_answer::<LimitedAccess>(response, INSTALLATION_TOKEN_ROUTE).await
        };
        let limited = self
            .rate_limit_pauses
            .note(installation_id, limited.await)?;
        Ok(limited.and_then(|access| {
            access
                .repositories
                .into_iter()
                .find(|repository| repository.id == repository_id)
        }))
    }

    pub(crate) async fn installation_repositories(
        &self,
        installation_id: u64,
    ) -> Result<Vec<GitHubRepository>, ApiError> {
        Ok(self
            .installation_pages::<RepositoriesPage, _>(
                installation_id,
                "/installation/repositories",
                "/installation/repositories",
                |page| page.repositories,
            )
            .await?
            .unwrap_or_default())
    }
}
