use super::{GitRepo, GitSnapshot, git_text_in_repo, transport::git_listing_command};
use std::{
    collections::BTreeMap,
    io::Read,
    process::Child,
    sync::mpsc::{Receiver, channel},
    thread::Builder,
    time::{Duration, Instant},
};

const LISTING_TIMEOUT: Duration = Duration::from_secs(20);

type Refs = BTreeMap<String, String>;

pub(crate) struct EarlyListing {
    url: String,
    asked: Instant,
    git: Child,
    output: Receiver<String>,
}

impl EarlyListing {
    pub(crate) fn ask(repo: &GitRepo, url: &str, bearer_token: &str) -> Option<Self> {
        let mut git = git_listing_command(repo, url, bearer_token).spawn().ok()?;
        let (send, output) = channel();
        let stdout = git.stdout.take();
        let listing = Self {
            url: url.to_string(),
            asked: Instant::now(),
            git,
            output,
        };
        let mut stdout = stdout?;
        Builder::new()
            .spawn(move || {
                let mut listed = String::new();
                if stdout.read_to_string(&mut listed).is_ok() {
                    send.send(listed).ok();
                }
            })
            .ok()?;
        Some(listing)
    }

    pub(crate) fn at(mut self, url: &str) -> Option<ServerRefs> {
        if self.url != url {
            return None;
        }
        let patience = LISTING_TIMEOUT.saturating_sub(self.asked.elapsed());
        let listed = self.output.recv_timeout(patience).ok()?;
        self.git.wait().ok()?.success().then_some(())?;
        let refs = listed
            .lines()
            .map(|line| line.split_once('\t'))
            .map(|line| line.map(|(oid, name)| (name.to_string(), oid.to_string())))
            .collect::<Option<Refs>>()?;
        Some(ServerRefs(refs))
    }
}

impl Drop for EarlyListing {
    fn drop(&mut self) {
        self.git.kill().ok();
        self.git.wait().ok();
    }
}

pub(crate) struct ServerRefs(Refs);

impl ServerRefs {
    pub(crate) fn has_new_branches(
        &self,
        repo: &GitRepo,
        checkout: &GitSnapshot,
        remote: &str,
    ) -> bool {
        let Some(mut saved) = saved_refs(repo, &format!("refs/remotes/{remote}/")) else {
            return true;
        };
        let saved_head = saved.remove("HEAD").is_some();
        let only_known = self.0.keys().all(|name| {
            name == "HEAD" || name.starts_with("refs/heads/") || name.starts_with("refs/requests/")
        });
        !checkout.fetches_only_branches(remote)
            || !only_known
            || saved_head != self.0.contains_key("HEAD")
            || saved != self.under("refs/heads/")
    }

    pub(crate) fn has_new_requests(
        &self,
        repo: &GitRepo,
        checkout: &GitSnapshot,
        (remote, view): (&str, &str),
    ) -> bool {
        let Some(saved) = saved_refs(repo, &format!("refs/scope/requests/{remote}/{view}/")) else {
            return true;
        };
        let listed = self.under("refs/requests/");
        !checkout.fetches_only_branches(remote)
            || listed
                .iter()
                .any(|(name, oid)| saved.get(name) != Some(oid))
            || checkout.prunes_on_fetch() && saved != listed
    }

    fn under(&self, prefix: &str) -> Refs {
        self.0
            .iter()
            .filter_map(|(name, oid)| Some((name.strip_prefix(prefix)?.to_string(), oid.clone())))
            .collect()
    }
}

fn saved_refs(repo: &GitRepo, prefix: &str) -> Option<Refs> {
    let format = "--format=%(refname) %(objectname)";
    let saved = git_text_in_repo(repo, &["for-each-ref", format, prefix]).ok()?;
    let refs = saved
        .lines()
        .filter_map(|line| line.strip_prefix(prefix)?.split_once(' '))
        .map(|(name, oid)| (name.to_string(), oid.to_string()))
        .collect();
    Some(refs)
}
