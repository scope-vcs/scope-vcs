use super::*;
use crate::git_transport::ScopeRemote;
use scope_domain::views::Views;
use std::time::{Duration, Instant};

const CONFIG_LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const CONFIG_LOCK_POLL: Duration = Duration::from_millis(20);

pub(crate) fn scope_remote_is_set_up(
    repo_root: &Path,
    remote: &str,
    remote_url: &str,
    api_url: &str,
) -> anyhow::Result<bool> {
    let Some(listing) = local_settings(repo_root)? else {
        return Ok(false);
    };
    let settings = listed(&listing);
    let holds = |key: &str, expected: &[&str]| {
        let key = normalized_config_key(key);
        settings
            .iter()
            .filter(|(name, _)| *name == key)
            .map(|(_, value)| *value)
            .eq(expected.iter().copied().map(Some))
    };
    let helper = credential_config_key(remote_url, "helper")?;
    let use_http_path = credential_config_key(remote_url, "useHttpPath")?;
    let credential_keys = [&helper, &use_http_path].map(|key| normalized_config_key(key));
    let sits_together = settings.windows(3).any(|neighbours| {
        neighbours
            .iter()
            .all(|(name, _)| credential_keys.iter().any(|key| key == name))
    });
    let has_includes = settings
        .iter()
        .any(|(name, _)| name.starts_with("include.") || name.starts_with("includeif."));
    Ok(sits_together
        && sign_in_first_changes(&settings, remote_url).is_empty()
        && !has_includes
        && holds(&helper, &["", SCOPE_GIT_CREDENTIAL_HELPER])
        && holds(&use_http_path, &["true"])
        && holds(SCOPE_API_URL_CONFIG_KEY, &[api_url])
        && holds(
            SCOPE_GIT_ORIGIN_CONFIG_KEY,
            &[&transport_origin(remote_url)?],
        )
        && holds(&format!("remote.{remote}.url"), &[remote_url])
        && holds(&format!("remote.{remote}.pushurl"), &[]))
}

pub(crate) fn install_scope_fetch_auth(
    repo_root: &Path,
    remote_url: &str,
    api_url: &str,
) -> anyhow::Result<()> {
    let helper_key = credential_config_key(remote_url, "helper")?;
    let use_http_path_key = credential_config_key(remote_url, "useHttpPath")?;
    let git_origin = transport_origin(remote_url)?;
    git_config(
        repo_root,
        &["--unset-all", &helper_key],
        "clear existing Scope Git credential helpers",
        true,
    )?;
    run_git_config(repo_root, &["--add", &helper_key, ""])?;
    run_git_config(
        repo_root,
        &["--add", &helper_key, SCOPE_GIT_CREDENTIAL_HELPER],
    )?;
    run_git_config(repo_root, &["--replace-all", &use_http_path_key, "true"])?;
    run_git_config(
        repo_root,
        &["--replace-all", SCOPE_API_URL_CONFIG_KEY, api_url],
    )?;
    run_git_config(
        repo_root,
        &["--replace-all", SCOPE_GIT_ORIGIN_CONFIG_KEY, &git_origin],
    )?;
    if let Some(listing) = local_settings(repo_root)? {
        for change in sign_in_first_changes(&listed(&listing), remote_url) {
            run_git_config(repo_root, &change.each_ref().map(String::as_str))?;
        }
    }
    Ok(())
}

fn local_settings(repo_root: &Path) -> anyhow::Result<Option<String>> {
    let output = git_output_in_repo(repo_root, &["config", "--local", "--null", "--list"])?;
    Ok(output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned()))
}

fn listed(listing: &str) -> Vec<(&str, Option<&str>)> {
    listing
        .split_terminator('\0')
        .map(|setting| match setting.split_once('\n') {
            Some((key, value)) => (key, Some(value)),
            None => (setting, None),
        })
        .collect()
}

pub(crate) fn scope_api_url_from_git_config(repo_root: &Path) -> anyhow::Result<Option<String>> {
    let output = Command::new("git")
        .current_dir(repo_root)
        .env("LC_ALL", "C")
        .args(["config", "--local", "--get", SCOPE_API_URL_CONFIG_KEY])
        .output()
        .context("read configured Scope API URL")?;
    if output.status.success() {
        let api_url = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return Ok((!api_url.is_empty()).then_some(api_url));
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.code() == Some(1)
        || stderr.trim() == "fatal: --local can only be used inside a git repository"
    {
        return Ok(None);
    }
    bail!(
        "read configured Scope API URL failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    )
}

pub(super) fn transport_origin(value: &str) -> anyhow::Result<String> {
    let mut url = Url::parse(value).context("parse Scope transport URL")?;
    url.set_username("").ok();
    url.set_password(None).ok();
    url.set_path("");
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.as_str().trim_end_matches('/').to_string())
}

fn run_git_config(repo_root: &Path, args: &[&str]) -> anyhow::Result<()> {
    git_config(
        repo_root,
        args,
        "configure Scope Git credential helper",
        false,
    )
}

fn git_config(
    repo_root: &Path,
    args: &[&str],
    action: &str,
    allow_missing: bool,
) -> anyhow::Result<()> {
    let status = Command::new("git")
        .current_dir(repo_root)
        .args(["config", "--local"])
        .args(args)
        .status()
        .with_context(|| action.to_string())?;
    if !status.success() && !(allow_missing && status.code() == Some(5)) {
        bail!("{action} failed");
    }
    Ok(())
}

pub(crate) fn sign_in_first_keys(remote_url: &str) -> [String; 2] {
    ["followRedirects", "proactiveAuth"]
        .map(|name| normalized_config_key(&format!("http.{remote_url}.{name}")))
}

fn sign_in_first_changes(settings: &[(&str, Option<&str>)], remote_url: &str) -> Vec<[String; 3]> {
    let always_needs_sign_in = ScopeRemote::from_url(remote_url)
        .is_ok_and(|remote| remote.view == *Views::builtin().full());
    if !always_needs_sign_in {
        return Vec::new();
    }
    let [redirects, sign_in] = sign_in_first_keys(remote_url);
    let last = |key: &str| settings.iter().rfind(|(name, _)| *name == key);
    let signs_in = last(&sign_in).map(|(_, value)| *value);
    if signs_in.is_some_and(|value| value != Some("basic")) {
        return Vec::new();
    }
    let chosen_redirects = settings
        .iter()
        .filter_map(|(name, value)| {
            let scope = name
                .strip_prefix("http.")?
                .strip_suffix("followredirects")?;
            remote_url
                .starts_with(scope.trim_end_matches(['.', '/']))
                .then_some((scope.len(), *value))
        })
        .max_by_key(|(length, _)| *length);
    if chosen_redirects.is_some_and(|(_, value)| value != Some("false")) {
        return signs_in
            .map(|_| ["--unset-all", &sign_in, "^basic$"].map(String::from))
            .into_iter()
            .collect();
    }
    let missing = [
        (last(&redirects).is_none(), redirects.as_str(), "false"),
        (signs_in.is_none(), sign_in.as_str(), "basic"),
    ];
    missing
        .into_iter()
        .filter(|(is_missing, ..)| *is_missing)
        .map(|(_, key, value)| ["--add", key, value].map(String::from))
        .collect()
}

fn credential_config_key(remote_url: &str, name: &str) -> anyhow::Result<String> {
    if remote_url.chars().any(char::is_control) {
        bail!("Scope Git remote URL cannot contain control characters");
    }
    Ok(format!("credential.{remote_url}.{name}"))
}

pub(crate) fn clear_scope_push_address(repo_root: &Path, remote: &str) -> anyhow::Result<()> {
    git_config(
        repo_root,
        &["--unset-all", &format!("remote.{remote}.pushurl")],
        "clear Scope push address",
        true,
    )
}

pub(crate) fn branch_config_value(
    repo: &GitRepo,
    branch: &str,
    key: &str,
) -> anyhow::Result<Option<String>> {
    let config_key = format!("branch.{branch}.{key}");
    let output = git_output_in_repo(repo, &["config", "--get", &config_key])?;
    if output.status.success() {
        let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return Ok((!value.is_empty()).then_some(value));
    }
    if output.status.code() == Some(1) {
        return Ok(None);
    }
    bail!(
        "read branch configuration failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    )
}

pub(crate) fn unset_branch_config_value(
    repo: &GitRepo,
    branch: &str,
    key: &str,
) -> anyhow::Result<()> {
    let config_key = format!("branch.{branch}.{key}");
    write_branch_config(repo, &["--unset", &config_key]).map(drop)
}

pub(crate) fn set_branch_config_value(
    repo: &GitRepo,
    branch: &str,
    key: &str,
    value: &str,
) -> anyhow::Result<()> {
    let config_key = format!("branch.{branch}.{key}");
    let output = write_branch_config(repo, &[&config_key, value])?;
    if !output.status.success() {
        bail!(
            "write branch configuration failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

fn write_branch_config(repo: &GitRepo, args: &[&str]) -> anyhow::Result<Output> {
    let args = [&["config", "--local"][..], args].concat();
    let started = Instant::now();
    loop {
        let output = git_output_in_repo(repo, &args)?;
        if !config_is_locked(&output) || started.elapsed() >= CONFIG_LOCK_TIMEOUT {
            return Ok(output);
        }
        std::thread::sleep(CONFIG_LOCK_POLL);
    }
}

fn config_is_locked(output: &Output) -> bool {
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    !output.status.success()
        && diagnostic.contains("could not lock config file")
        && diagnostic.contains("File exists")
}
