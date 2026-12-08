use super::{access::NativeRepo, rebuild::ensure_current_policy, storage};
use crate::{error::ApiError, git::command::git_command_output_with_timeout, state::AppState};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_postgres::db::{NativeExportSnapshot, NativeRequestRevision, NativeZoneOps};
use scope_vcs::{DeltaOp, ObjectId, ZoneEntry};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const MAX_EXPORT_CHANGES: usize = 256;
pub(crate) const MAIN_GIT_REF: &str = "refs/heads/main";
pub(crate) const REQUEST_GIT_REF_PREFIX: &str = "refs/requests/";
const MAX_EXPORT_BYTES: u64 = 256 * 1024 * 1024;
const SNAPSHOT_AUTHOR: &str = "Scope";
const SNAPSHOT_MESSAGE: &str = "Scope snapshot\n";
const BARE_REPO: &str = "repo.git";

pub(crate) type ZoneSeqs = BTreeMap<ZoneId, u64>;
type Tree = BTreeMap<ScopePath, ZoneEntry>;
type Edit = (ScopePath, Option<ZoneEntry>);

pub(crate) struct RequestTip {
    pub(crate) branch: String,
    pub(crate) author_id: String,
    pub(crate) revision: NativeRequestRevision,
}

pub(crate) struct ExportedRepo {
    _dir: tempfile::TempDir,
    repo: PathBuf,
    pub(crate) zone_heads: ZoneSeqs,
    pub(crate) ref_heads: BTreeMap<String, String>,
    pub(crate) commit_seqs: BTreeMap<String, ZoneSeqs>,
}

impl ExportedRepo {
    pub(crate) fn main_oid(&self) -> Option<&String> {
        self.ref_heads.get(MAIN_GIT_REF)
    }
}

impl AsRef<Path> for ExportedRepo {
    fn as_ref(&self) -> &Path {
        &self.repo
    }
}

fn request_git_ref(branch: &str) -> Option<String> {
    let valid = branch.split('/').all(|part| {
        !part.is_empty()
            && !part.starts_with('.')
            && !part.ends_with(".lock")
            && !part.contains("..")
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    });
    valid.then(|| format!("{REQUEST_GIT_REF_PREFIX}{branch}"))
}

enum Content {
    Full(Tree),
    Edits(Vec<Edit>),
}

struct Planned {
    git_ref: String,
    parent: Option<usize>,
    author: String,
    time: i64,
    message: String,
    content: Content,
}

#[derive(Default)]
struct Plan {
    commits: Vec<Planned>,
    main_tip: Option<usize>,
    states: Vec<(ZoneSeqs, Option<usize>)>,
    request_tips: Vec<(String, usize)>,
    published: BTreeMap<ObjectId, u64>,
    drafts: BTreeMap<ObjectId, u64>,
}

impl Plan {
    fn push(&mut self, commit: Planned) -> usize {
        let blobs = match &commit.content {
            Content::Full(tree) => tree.values().collect::<Vec<_>>(),
            Content::Edits(edits) => edits
                .iter()
                .filter_map(|(_, entry)| entry.as_ref())
                .collect(),
        };
        let target = if commit.git_ref == MAIN_GIT_REF {
            &mut self.published
        } else {
            &mut self.drafts
        };
        for entry in blobs {
            target.insert(entry.object_id, entry.size_bytes);
        }
        self.commits.push(commit);
        self.commits.len() - 1
    }

    fn base_of(&self, base: &ZoneSeqs) -> Option<Option<usize>> {
        self.states
            .iter()
            .rev()
            .find(|(state, _)| state == base)
            .map(|(_, tip)| *tip)
    }
}

fn visible(repo: &NativeRepo, zone: &ZoneId, path: &ScopePath) -> bool {
    repo.reads_zone(zone)
        && repo
            .repo_config
            .views()
            .shows(&repo.view, path, &repo.repo_config.label_for_path(path))
}

fn edit(op: &DeltaOp) -> Edit {
    match op {
        DeltaOp::Upsert {
            path,
            mode,
            object_id,
            size_bytes,
        } => (
            path.clone(),
            Some(ZoneEntry {
                path: path.clone(),
                mode: *mode,
                object_id: *object_id,
                size_bytes: *size_bytes,
            }),
        ),
        DeltaOp::Delete { path } => (path.clone(), None),
    }
}

fn visible_tree<'a>(
    repo: &NativeRepo,
    zones: impl IntoIterator<Item = (&'a ZoneId, &'a [ZoneEntry])>,
) -> Tree {
    zones
        .into_iter()
        .flat_map(|(zone, entries)| {
            entries
                .iter()
                .filter(move |entry| visible(repo, zone, &entry.path))
        })
        .map(|entry| (entry.path.clone(), entry.clone()))
        .collect()
}

fn snapshot_commit(git_ref: &str, tree: Tree) -> Planned {
    Planned {
        git_ref: git_ref.to_string(),
        parent: None,
        author: SNAPSHOT_AUTHOR.to_string(),
        time: 0,
        message: SNAPSHOT_MESSAGE.to_string(),
        content: Content::Full(tree),
    }
}

fn plan_main(repo: &NativeRepo, snapshot: &NativeExportSnapshot) -> Plan {
    let mut plan = Plan::default();
    let mut seqs = snapshot
        .zones
        .iter()
        .map(|(zone, export)| (zone.clone(), export.base_seq))
        .collect::<ZoneSeqs>();
    if seqs.values().any(|seq| *seq > 0) {
        let tree = visible_tree(
            repo,
            snapshot
                .zones
                .iter()
                .map(|(zone, export)| (zone, export.base_entries.as_slice())),
        );
        plan.main_tip = Some(plan.push(snapshot_commit(MAIN_GIT_REF, tree)));
    }
    plan.states.push((seqs.clone(), plan.main_tip));
    for change in &snapshot.changes {
        let mut edits = Vec::new();
        for zone in &change.zones {
            seqs.insert(zone.zone.clone(), zone.zone_seq);
            edits.extend(
                zone.ops
                    .iter()
                    .filter(|op| visible(repo, &zone.zone, op.path()))
                    .map(edit),
            );
        }
        if !edits.is_empty() {
            let commit = Planned {
                git_ref: MAIN_GIT_REF.to_string(),
                parent: plan.main_tip,
                author: change.author_id.clone(),
                time: change.occurred_at_unix,
                message: change.message.clone(),
                content: Content::Edits(edits),
            };
            plan.main_tip = Some(plan.push(commit));
        }
        plan.states.push((seqs.clone(), plan.main_tip));
    }
    plan
}

fn request_edits(repo: &NativeRepo, ops: &NativeZoneOps) -> Vec<Edit> {
    ops.iter()
        .flat_map(|(zone, ops)| {
            ops.iter()
                .filter(move |op| visible(repo, zone, op.path()))
                .map(edit)
        })
        .collect()
}

async fn plan_request(
    state: &AppState,
    repo: &NativeRepo,
    plan: &mut Plan,
    tip: &RequestTip,
) -> Result<(), ApiError> {
    let Some(git_ref) = request_git_ref(&tip.branch) else {
        return Ok(());
    };
    let base = repo
        .zones
        .iter()
        .map(|zone| {
            let seq = tip.revision.base_zone_seqs.get(zone).copied();
            (zone.clone(), seq.unwrap_or(0))
        })
        .collect::<ZoneSeqs>();
    let parent = match plan.base_of(&base) {
        Some(parent) => parent,
        None => {
            let store = state.metadata.native_vcs();
            let mut entries = BTreeMap::new();
            for (zone, seq) in base.iter().filter(|(_, seq)| **seq > 0) {
                let at = store.zone_entries_at(&repo.repo_id, zone, *seq).await?;
                entries.insert(zone.clone(), at);
            }
            let tree = visible_tree(repo, entries.iter().map(|(z, e)| (z, e.as_slice())));
            Some(plan.push(snapshot_commit(&git_ref, tree)))
        }
    };
    let commit = Planned {
        git_ref: git_ref.clone(),
        parent,
        author: tip.author_id.clone(),
        time: i64::try_from(tip.revision.created_at_unix).unwrap_or(i64::MAX),
        message: tip.revision.message.clone(),
        content: Content::Edits(request_edits(repo, &tip.revision.tree_ops())),
    };
    let index = plan.push(commit);
    plan.request_tips.push((git_ref, index));
    Ok(())
}

async fn load_blobs(
    state: &AppState,
    repo: &NativeRepo,
    plan: &Plan,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, ApiError> {
    let drafts = plan
        .drafts
        .iter()
        .filter(|(id, _)| !plan.published.contains_key(id))
        .collect::<BTreeMap<_, _>>();
    let total = plan
        .published
        .values()
        .chain(drafts.values().copied())
        .fold(0_u64, |total, size| total.saturating_add(*size));
    if total > MAX_EXPORT_BYTES {
        return Err(ApiError::payload_too_large(format!(
            "this view holds more than {MAX_EXPORT_BYTES} bytes, too much to serve over Git; use scope clone --native"
        )));
    }
    let mut blobs = BTreeMap::new();
    for (ids, published_only) in [
        (plan.published.keys().copied().collect::<Vec<_>>(), true),
        (drafts.keys().map(|id| **id).collect(), false),
    ] {
        if !ids.is_empty() {
            let loaded =
                storage::load_objects(state, repo, &ids, MAX_EXPORT_BYTES, published_only).await?;
            blobs.extend(loaded);
        }
    }
    if let Some(missing) = plan
        .published
        .keys()
        .chain(drafts.keys().copied())
        .find(|id| !blobs.contains_key(id))
    {
        return Err(ApiError::internal_message(format!(
            "native object {missing} is missing from storage"
        )));
    }
    Ok(blobs)
}

fn quote_path(path: &ScopePath) -> String {
    let mut quoted = String::from("\"");
    for character in path.as_str().trim_start_matches('/').chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            control if control.is_control() => {
                let mut buffer = [0_u8; 4];
                for byte in control.encode_utf8(&mut buffer).bytes() {
                    quoted.push_str(&format!("\\{byte:03o}"));
                }
            }
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

pub(crate) fn git_identity(author_id: &str) -> String {
    let name = author_id
        .chars()
        .filter(|character| !matches!(character, '<' | '>') && !character.is_control())
        .collect::<String>();
    let name = name.trim();
    let name = if name.is_empty() { "scope" } else { name };
    let email = name.to_ascii_lowercase().replace(char::is_whitespace, "-");
    format!("{name} <{email}@scope.invalid>")
}

fn fast_import_stream(plan: &Plan, blobs: &BTreeMap<ObjectId, Vec<u8>>) -> Vec<u8> {
    let capacity = blobs.values().map(|bytes| bytes.len() + 64).sum::<usize>();
    let mut stream = Vec::with_capacity(capacity + plan.commits.len() * 256);
    let mut marks = BTreeMap::new();
    for (index, (id, bytes)) in blobs.iter().enumerate() {
        marks.insert(*id, index + 1);
        stream.extend(format!("blob\nmark :{}\ndata {}\n", index + 1, bytes.len()).bytes());
        stream.extend_from_slice(bytes);
        stream.push(b'\n');
    }
    let commit_mark = |index: usize| blobs.len() + 1 + index;
    for (index, commit) in plan.commits.iter().enumerate() {
        let identity = git_identity(&commit.author);
        let time = commit.time.max(0);
        let mut message = commit.message.clone();
        if !message.ends_with('\n') {
            message.push('\n');
        }
        let mut header = format!(
            "commit {}\nmark :{}\nauthor {identity} {time} +0000\ncommitter {identity} {time} +0000\ndata {}\n{message}",
            commit.git_ref,
            commit_mark(index),
            message.len(),
        );
        if let Some(parent) = commit.parent {
            header.push_str(&format!("from :{}\n", commit_mark(parent)));
        }
        let mut modify = |path: &ScopePath, entry: Option<&ZoneEntry>| match entry {
            Some(entry) => {
                let mark = marks.get(&entry.object_id).copied().unwrap_or_default();
                let mode = entry.mode.bits();
                header.push_str(&format!("M {mode:o} :{mark} {}\n", quote_path(path)));
            }
            None => {
                header.push_str(&format!("D {}\n", quote_path(path)));
            }
        };
        match &commit.content {
            Content::Full(tree) => {
                for (path, entry) in tree {
                    modify(path, Some(entry));
                }
            }
            Content::Edits(edits) => {
                for (path, entry) in edits {
                    modify(path, entry.as_ref());
                }
            }
        }
        header.push('\n');
        stream.extend(header.bytes());
    }
    stream.extend_from_slice(b"done\n");
    stream
}

fn materialize(
    root: &Path,
    stream: Vec<u8>,
    timeout: Duration,
) -> Result<BTreeMap<usize, String>, ApiError> {
    let repo = root.join(BARE_REPO);
    git_command_output_with_timeout(
        Command::new("git")
            .args(["init", "--bare", "--quiet", "--initial-branch=main"])
            .arg(&repo),
        None,
        timeout,
    )?;
    let marks_file = root.join("marks");
    git_command_output_with_timeout(
        Command::new("git")
            .arg("--git-dir")
            .arg(&repo)
            .args(["fast-import", "--quiet", "--done"])
            .arg(format!("--export-marks={}", marks_file.display())),
        Some(stream),
        timeout,
    )?;
    let marks = match std::fs::read_to_string(&marks_file) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        read => read.map_err(ApiError::internal)?,
    };
    marks
        .lines()
        .map(|line| {
            let (mark, oid) = line
                .strip_prefix(':')
                .and_then(|line| line.split_once(' '))
                .ok_or_else(|| {
                    ApiError::internal_message("git fast-import wrote malformed marks")
                })?;
            let mark = mark
                .parse::<usize>()
                .map_err(|_| ApiError::internal_message("git fast-import wrote malformed marks"))?;
            Ok((mark, oid.to_string()))
        })
        .collect()
}

pub(super) async fn export(
    state: &AppState,
    repo: &NativeRepo,
    requests: &[RequestTip],
) -> Result<ExportedRepo, ApiError> {
    ensure_current_policy(state, repo).await?;
    let snapshot = state
        .metadata
        .native_vcs()
        .export_snapshot(&repo.repo_id, &repo.zones, MAX_EXPORT_CHANGES)
        .await?;
    let zone_heads = snapshot
        .zones
        .iter()
        .map(|(zone, export)| (zone.clone(), export.head.head_seq))
        .collect::<ZoneSeqs>();
    let mut plan = plan_main(repo, &snapshot);
    for tip in requests {
        plan_request(state, repo, &mut plan, tip).await?;
    }
    let blobs = load_blobs(state, repo, &plan).await?;
    let blob_count = blobs.len();
    let dir = tempfile::Builder::new()
        .prefix("scope-native-git-")
        .tempdir()
        .map_err(ApiError::internal)?;
    let root = dir.path().to_path_buf();
    let timeout = state.runtime_budgets.git_command_timeout();
    let (plan, marks) = crate::git::blocking::run(move || {
        let stream = fast_import_stream(&plan, &blobs);
        drop(blobs);
        let marks = materialize(&root, stream, timeout)?;
        Ok((plan, marks))
    })
    .await?;
    let oid = |index: usize| {
        marks
            .get(&(blob_count + 1 + index))
            .cloned()
            .ok_or_else(|| ApiError::internal_message("git fast-import lost an exported commit"))
    };
    let mut ref_heads = BTreeMap::new();
    if let Some(main) = plan.main_tip {
        ref_heads.insert(MAIN_GIT_REF.to_string(), oid(main)?);
    }
    for (git_ref, index) in &plan.request_tips {
        ref_heads.insert(git_ref.clone(), oid(*index)?);
    }
    let mut commit_seqs = BTreeMap::new();
    for (seqs, tip) in plan.states {
        if let Some(tip) = tip {
            commit_seqs.insert(oid(tip)?, seqs);
        }
    }
    Ok(ExportedRepo {
        repo: dir.path().join(BARE_REPO),
        _dir: dir,
        zone_heads,
        ref_heads,
        commit_seqs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_refs_reject_unsafe_branch_names() {
        assert_eq!(
            request_git_ref("feature/login").as_deref(),
            Some("refs/requests/feature/login")
        );
        for unsafe_name in ["", "a..b", ".hidden", "x.lock", "a b", "a//b", "a/"] {
            assert_eq!(request_git_ref(unsafe_name), None, "{unsafe_name}");
        }
    }

    #[test]
    fn paths_are_quoted_for_fast_import() {
        let path = ScopePath::parse("/dir/we\"ird\\name").unwrap();
        assert_eq!(quote_path(&path), "\"dir/we\\\"ird\\\\name\"");
    }

    #[test]
    fn identities_strip_angle_brackets() {
        assert_eq!(git_identity("user_<1>"), "user_1 <user_1@scope.invalid>");
        assert_eq!(git_identity("<>"), "scope <scope@scope.invalid>");
    }
}
