use super::{GitHubMainRepo, GitHubMainSyncer, MainSyncStop, Uploads, write};
use scope_domain::{
    github::main_sync::GITHUB_MAIN_EMPTY_MESSAGE, policy::ScopePath,
    repo_control::is_agent_context_path,
};
use scope_vcs::{DeltaOp, FileMode, WriteTarget};
use std::{collections::BTreeSet, path::Path};

impl GitHubMainSyncer<'_> {
    pub(super) async fn import_files(
        &self,
        repo: &Path,
        github: &str,
    ) -> Result<write::GitHubFiles, MainSyncStop> {
        let timeout = self.state.runtime_budgets.git_command_timeout();
        let path = repo.to_path_buf();
        let revision = github.to_string();
        let check_links = self.writer.main_target == WriteTarget::FirstPrivateImport;
        let (batches, links) = crate::git::run_blocking(move || {
            let batches = GitHubMainRepo {
                path: &path,
                timeout,
            }
            .import_batches(&revision)?;
            let targets = check_links
                .then(|| LinkTargets::new(batches.iter().flat_map(|batch| batch.entries())));
            Ok((batches, targets))
        })
        .await?;
        if batches.is_empty() {
            return Err(MainSyncStop::Paused(GITHUB_MAIN_EMPTY_MESSAGE.to_string()));
        }
        let mut files = write::GitHubFiles::default();
        let stage = async {
            for batch in batches {
                let path = repo.to_path_buf();
                let change = crate::git::run_blocking(move || batch.read(&path, timeout)).await?;
                if let Some(refusal) = self.file_refusal(self.writer.main_target, &change.ops) {
                    return Err(MainSyncStop::Paused(refusal));
                }
                let uploads = Uploads::verify(change.uploads)?;
                if let Some(links) = &links {
                    links.check(&change.ops, &uploads)?;
                }
                files
                    .stage(self.state, &self.writer, change.ops, uploads)
                    .await?;
            }
            Ok(())
        }
        .await;
        if let Err(error) = stage {
            files.discard(self.state).await;
            return Err(error);
        }
        Ok(files)
    }
}

#[derive(Default)]
struct LinkTargets {
    files: BTreeSet<String>,
    links: BTreeSet<String>,
}

impl LinkTargets {
    fn new<'a>(entries: impl Iterator<Item = (&'a ScopePath, FileMode)>) -> Self {
        let mut targets = Self::default();
        for (path, mode) in entries {
            targets.files.insert(path.as_str().to_owned());
            if mode == FileMode::Symlink {
                targets.links.insert(path.as_str().to_owned());
            }
        }
        targets
    }

    fn has_child(paths: &BTreeSet<String>, folder: &str) -> bool {
        let prefix = format!("{folder}/");
        paths
            .range(prefix.clone()..)
            .next()
            .is_some_and(|path| path.starts_with(&prefix))
    }

    fn check(&self, ops: &[DeltaOp], uploads: &Uploads) -> Result<(), MainSyncStop> {
        for op in ops {
            let DeltaOp::Upsert {
                path,
                mode: FileMode::Symlink,
                object_id,
                ..
            } = op
            else {
                continue;
            };
            if is_agent_context_path(path)
                && !uploads
                    .get(object_id)
                    .is_some_and(|bytes| self.contains(path, bytes))
            {
                return Err(MainSyncStop::Paused(format!(
                    "{path} must point directly to a file or a folder without other links in this repository. Fix the link on GitHub and retry."
                )));
            }
        }
        Ok(())
    }

    fn contains(&self, path: &ScopePath, bytes: &[u8]) -> bool {
        let Ok(link) = std::str::from_utf8(bytes) else {
            return false;
        };
        if link.is_empty()
            || link.len() > 4096
            || link.starts_with('/')
            || link.contains(['\\', ':', '\0'])
        {
            return false;
        }
        let Some((folder, _)) = path.as_str().rsplit_once('/') else {
            return false;
        };
        let mut target = folder.to_owned();
        for part in link.split('/') {
            if !target.is_empty() && !Self::has_child(&self.files, &target) {
                return false;
            }
            match part {
                "" | "." => {}
                ".." => {
                    let Some(slash) = target.rfind('/') else {
                        return false;
                    };
                    target.truncate(slash);
                }
                name => {
                    target.push('/');
                    target.push_str(name);
                }
            }
        }
        !target.is_empty()
            && !self.links.contains(&target)
            && (self.files.contains(&target)
                || (Self::has_child(&self.files, &target)
                    && !Self::has_child(&self.links, &target)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_links_only_resolve_inside_the_imported_tree() {
        let link = ScopePath::parse("/.claude/skills").unwrap();
        let script = ScopePath::parse("/.agents/skills/build.sh").unwrap();
        let other = ScopePath::parse("/tools/nested").unwrap();
        let targets = LinkTargets::new(
            [
                (&link, FileMode::Symlink),
                (&script, FileMode::Executable),
                (&other, FileMode::Symlink),
            ]
            .into_iter(),
        );
        for good in ["../.agents/skills", "../.agents/skills/build.sh"] {
            assert!(targets.contains(&link, good.as_bytes()), "{good}");
        }
        for bad in [
            "",
            ".",
            "..",
            "skills",
            "../tools",
            "../tools/nested",
            "../tools/nested/../../.agents/skills",
            "../missing",
            "../../.agents/skills",
            "/.agents/skills",
            "C:/data",
            "..\\tools",
            "../.agents/skills/build.sh/..",
        ] {
            assert!(!targets.contains(&link, bad.as_bytes()), "{bad}");
        }
    }
}
