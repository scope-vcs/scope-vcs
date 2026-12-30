use super::*;

#[derive(Clone, Debug)]
pub(crate) struct GitSnapshot {
    branch: Option<String>,
    config: Vec<ConfigEntry>,
    remotes: Vec<RemoteUrls>,
}

#[derive(Clone, Debug)]
struct ConfigEntry {
    local: bool,
    key: String,
    value: String,
}

#[derive(Clone, Debug)]
struct RemoteUrls {
    name: String,
    fetch: Option<String>,
    push: Option<String>,
}

impl GitSnapshot {
    pub(crate) fn read(repo: &GitRepo) -> anyhow::Result<Self> {
        let branch = git_output_in_repo(repo, &["branch", "--show-current"])?;
        let branch = branch
            .status
            .success()
            .then(|| String::from_utf8_lossy(&branch.stdout).trim().to_string())
            .filter(|branch| !branch.is_empty());
        Self::read_on(repo, branch)
    }

    pub(crate) fn read_on(repo: &GitRepo, branch: Option<String>) -> anyhow::Result<Self> {
        let config = git_output_in_repo(
            repo,
            &[
                "config",
                "--null",
                "--list",
                "--show-scope",
                "--show-origin",
            ],
        )?;
        if !config.status.success() {
            bail!(
                "read Git configuration failed: {}",
                String::from_utf8_lossy(&config.stderr).trim()
            );
        }
        let remotes = git_output_in_repo(repo, &["remote", "--verbose"])?;
        if !remotes.status.success() {
            bail!("list Git remotes failed");
        }
        let mut remotes = remote_urls(&String::from_utf8_lossy(&remotes.stdout));
        for remote in &mut remotes {
            if remote.fetch.is_none() {
                remote.fetch = Some(git_text_in_repo(
                    repo,
                    &["remote", "get-url", &remote.name],
                )?);
                if remote.push.is_none() {
                    remote.push = Some(git_text_in_repo(
                        repo,
                        &["remote", "get-url", "--push", &remote.name],
                    )?);
                }
            }
        }
        Ok(Self {
            branch,
            config: config_entries(&String::from_utf8_lossy(&config.stdout)),
            remotes,
        })
    }

    pub(crate) fn branch(&self) -> Option<&str> {
        self.branch.as_deref()
    }

    pub(crate) fn branch_config_value(&self, branch: &str, key: &str) -> Option<&str> {
        self.value(&format!("branch.{branch}.{key}"), false)
    }

    pub(crate) fn scope_api_url(&self) -> Option<&str> {
        self.value(SCOPE_API_URL_CONFIG_KEY, true)
    }

    pub(crate) fn scope_git_origin(&self, fallback_url: &str) -> anyhow::Result<String> {
        match self.value(SCOPE_GIT_ORIGIN_CONFIG_KEY, true) {
            Some(origin) => Ok(origin.to_string()),
            None => transport_origin(fallback_url),
        }
    }

    pub(crate) fn fetches_only_branches(&self, remote: &str) -> bool {
        let own = format!("remote.{remote}.");
        let default = format!("+refs/heads/*:refs/remotes/{remote}/*");
        let usual = |entry: &ConfigEntry| match entry.key.strip_prefix(&own) {
            Some("fetch") => entry.value == default,
            Some(name) => matches!(name, "url" | "pushurl"),
            None => {
                entry.key == "fetch.prune"
                    || entry.key != "submodule.recurse" && !entry.key.starts_with("fetch.")
            }
        };
        let fetched = format!("{own}fetch");
        self.config.iter().all(usual)
            && self
                .config
                .iter()
                .filter(|entry| entry.key == fetched)
                .count()
                == 1
    }

    pub(crate) fn prunes_on_fetch(&self) -> bool {
        self.config.iter().any(|entry| entry.key == "fetch.prune")
    }

    pub(crate) fn remote_names(&self) -> impl Iterator<Item = &str> {
        self.remotes.iter().map(|remote| remote.name.as_str())
    }

    pub(crate) fn remote_fetch_url(&self, remote: &str) -> anyhow::Result<&str> {
        self.remote_url(remote, false)
    }

    pub(crate) fn remote_push_url(&self, remote: &str) -> anyhow::Result<&str> {
        self.remote_url(remote, true)
    }

    fn remote_url(&self, remote: &str, push: bool) -> anyhow::Result<&str> {
        let urls = self
            .remotes
            .iter()
            .find(|urls| urls.name == remote)
            .and_then(|urls| if push { &urls.push } else { &urls.fetch }.as_deref())
            .ok_or_else(|| {
                crate::error::CliError::usage(format!(
                    "Scope remote '{remote}' is not configured. Run: scope init"
                ))
            })?;
        if urls.is_empty() {
            let direction = if push { "push" } else { "fetch" };
            return Err(crate::error::CliError::usage(format!(
                "Scope remote '{remote}' has an empty {direction} URL"
            ))
            .into());
        }
        Ok(urls)
    }

    fn value(&self, key: &str, local_only: bool) -> Option<&str> {
        let key = normalized_config_key(key);
        self.config
            .iter()
            .rev()
            .find(|entry| entry.key == key && (entry.local || !local_only))
            .map(|entry| entry.value.trim())
            .filter(|value| !value.is_empty())
    }
}

pub(super) fn normalized_config_key(key: &str) -> String {
    let (head, name) = key.rsplit_once('.').unwrap_or(("", key));
    match head.split_once('.') {
        Some((section, subsection)) => format!(
            "{}.{subsection}.{}",
            section.to_ascii_lowercase(),
            name.to_ascii_lowercase()
        ),
        None => format!(
            "{}.{}",
            head.to_ascii_lowercase(),
            name.to_ascii_lowercase()
        ),
    }
}

fn config_entries(listing: &str) -> Vec<ConfigEntry> {
    let mut fields = listing.split('\0');
    let mut local_file = None;
    let mut entries = Vec::new();
    while let (Some(scope), Some(origin), Some(entry)) =
        (fields.next(), fields.next(), fields.next())
    {
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        let local = scope == "local" && *local_file.get_or_insert(origin) == origin;
        entries.push(ConfigEntry {
            local,
            key: key.to_string(),
            value: value.to_string(),
        });
    }
    entries
}

fn remote_urls(listing: &str) -> Vec<RemoteUrls> {
    let mut remotes: Vec<RemoteUrls> = Vec::new();
    let mut current: Option<RemoteUrls> = None;
    for line in listing.lines() {
        let (name, url) = line.split_once('\t').unwrap_or((line, ""));
        if current.as_ref().is_some_and(|remote| remote.name != name) {
            remotes.extend(current.take());
        }
        let remote = current.get_or_insert_with(|| RemoteUrls {
            name: name.to_string(),
            fetch: None,
            push: None,
        });
        if let Some(push) = url.strip_suffix(" (push)") {
            remote.push.get_or_insert_with(|| push.to_string());
        } else if let Some((fetch, _)) = url.rsplit_once(" (fetch)") {
            remote.fetch = Some(fetch.to_string());
        }
    }
    remotes.extend(current);
    remotes
}
