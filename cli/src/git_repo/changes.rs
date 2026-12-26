use super::*;

pub(crate) fn changed_paths_since_scope_base_at_commit(
    repo: &GitRepo,
    base_oid_or_ref: Option<&str>,
    commit_oid: &str,
) -> anyhow::Result<Vec<GitChangedPath>> {
    match base_oid_or_ref {
        Some(base) => {
            let output = git_output_in_repo(
                repo,
                &[
                    "diff",
                    "--name-status",
                    "-z",
                    "--find-renames",
                    &format!("{base}..{commit_oid}"),
                    "--",
                ],
            )?;
            if !output.status.success() {
                bail!("inspect committed changes for Scope push review failed");
            }

            parse_name_status(&output.stdout)
        }
        None => {
            let output = git_output_in_repo(repo, &["ls-tree", "-rz", "--name-only", commit_oid])?;
            if !output.status.success() {
                bail!("inspect committed files for Scope first push review failed");
            }

            parse_tree_paths_as_added(&output.stdout)
        }
    }
}

pub(crate) fn worktree_file_paths(repo: &GitRepo) -> anyhow::Result<Vec<String>> {
    let output = git_output_in_repo(
        repo,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )?;
    if !output.status.success() {
        bail!("inspect Git worktree files failed");
    }

    let deleted_output = git_output_in_repo(repo, &["ls-files", "-z", "--deleted"])?;
    if !deleted_output.status.success() {
        bail!("inspect deleted Git worktree files failed");
    }

    Ok(exclude_deleted_paths(
        parse_nul_paths(&output.stdout)?,
        parse_nul_paths(&deleted_output.stdout)?,
    ))
}

pub(crate) fn committed_file_paths_at_commit(
    repo: &GitRepo,
    commit_oid: &str,
) -> anyhow::Result<Vec<String>> {
    let output = git_output_in_repo(repo, &["ls-tree", "-rz", "--name-only", commit_oid])?;
    if !output.status.success() {
        bail!("inspect committed files for Scope review failed");
    }

    parse_nul_paths(&output.stdout)
}

fn parse_name_status(output: &[u8]) -> anyhow::Result<Vec<GitChangedPath>> {
    let mut fields = output
        .strip_suffix(&[0])
        .unwrap_or(output)
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty());
    let mut changes = Vec::new();
    while let Some(status) = fields.next() {
        let status = std::str::from_utf8(status).context("Git change status is not UTF-8")?;
        let path = fields.next().context("Git change is missing its path")?;
        let (previous_path, path) = if status.starts_with(['R', 'C']) {
            (
                Some(decode_path(path)?),
                fields
                    .next()
                    .context("Git rename is missing its destination")?,
            )
        } else {
            (None, path)
        };
        changes.push(GitChangedPath {
            status: status.to_owned(),
            path: decode_path(path)?,
            previous_path,
        });
    }
    Ok(changes)
}

fn parse_tree_paths_as_added(output: &[u8]) -> anyhow::Result<Vec<GitChangedPath>> {
    Ok(parse_nul_paths(output)?
        .into_iter()
        .map(|path| GitChangedPath {
            status: "A".to_string(),
            path,
            previous_path: None,
        })
        .collect())
}

fn decode_path(path: &[u8]) -> anyhow::Result<String> {
    String::from_utf8(path.to_vec()).map_err(|_| crate::error::CliError::usage(
        "Git contains a filename that is not UTF-8; rename it to a UTF-8 filename before using Scope"
    ).into())
}

pub(super) fn parse_nul_paths(output: &[u8]) -> anyhow::Result<Vec<String>> {
    output
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(decode_path)
        .collect()
}

fn exclude_deleted_paths(paths: Vec<String>, deleted_paths: Vec<String>) -> Vec<String> {
    let deleted_paths = deleted_paths.into_iter().collect::<BTreeSet<_>>();
    paths
        .into_iter()
        .filter(|path| !deleted_paths.contains(path))
        .collect()
}
