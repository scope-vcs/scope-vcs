use scope_domain::repo_config::RepoConfig;

pub fn policy_digest(repo_config: &RepoConfig) -> String {
    serde_json::to_vec(&(
        &repo_config.files,
        repo_config.views(),
        &repo_config.history,
    ))
    .map(|canonical| blake3::hash(&canonical).to_hex().to_string())
    .unwrap_or_default()
}
