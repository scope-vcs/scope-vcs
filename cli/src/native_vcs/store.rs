use super::{
    fsio::{read_json, seal_read_only, set_mode, temp_sibling, write_atomic, write_json},
    paths::store_root,
};
use crate::error::CliError;
use anyhow::Context;
use scope_domain::{
    repo_config::RepoConfig,
    views::{ViewId, Views, ZoneId},
};
use scope_vcs::{ChangeId, FileMode, ObjectId, ZoneDelta, ZoneEntry, ZoneManifest, blob_id};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read as _},
    path::{Path, PathBuf},
};

fn remove_if_present(path: &Path) -> io::Result<()> {
    set_mode(path, FileMode::Regular).ok();
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        Ok(()) | Err(_) => Ok(()),
    }
}

const STORE_FORMAT: u32 = 2;
const ZSTD_LEVEL: i32 = 3;
const MAX_STORE_OBJECT_BYTES: u64 = 1 << 30;

fn decode_object(id: &ObjectId, stored: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = (!stored.is_empty())
        .then(|| zstd::stream::Decoder::new(stored).ok())
        .flatten()?;
    let mut bytes = Vec::new();
    decoder
        .by_ref()
        .take(MAX_STORE_OBJECT_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_STORE_OBJECT_BYTES && blob_id(&bytes) == *id).then_some(bytes)
}

fn replace_object(temp: &Path, path: &Path) -> io::Result<()> {
    match fs::rename(temp, path) {
        #[cfg(not(unix))]
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::PermissionDenied | io::ErrorKind::AlreadyExists
            ) =>
        {
            remove_if_present(path)?;
            fs::rename(temp, path)
        }
        result => result,
    }
}

fn write_object(id: &ObjectId, path: &Path, raw: &[u8]) -> anyhow::Result<()> {
    let stored =
        zstd::bulk::compress(raw, ZSTD_LEVEL).with_context(|| format!("compress object {id}"))?;
    fs::create_dir_all(
        path.parent()
            .ok_or_else(|| anyhow::anyhow!("object path has no parent"))?,
    )?;
    let temp = temp_sibling(path)?;
    let written = fs::write(&temp, stored)
        .and_then(|()| seal_read_only(&temp))
        .and_then(|()| replace_object(&temp, path));
    if written.is_err() {
        fs::remove_file(&temp).ok();
    }
    written.with_context(|| format!("store object {id}"))
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ZoneState {
    pub head_seq: u64,
    pub complete: bool,
    pub entries: Vec<ZoneEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_change_id: Option<ChangeId>,
}

impl ZoneState {
    pub(crate) fn manifest(&self) -> anyhow::Result<ZoneManifest> {
        ZoneManifest::from_entries(self.entries.clone()).context("read cached zone manifest")
    }

    pub(crate) fn from_manifest(
        head_seq: u64,
        complete: bool,
        manifest: ZoneManifest,
        last_change_id: Option<ChangeId>,
    ) -> Self {
        Self {
            head_seq,
            complete,
            entries: manifest.into_entries(),
            last_change_id,
        }
    }

    pub(crate) fn should_replace_with(
        current: Option<&Self>,
        head_seq: u64,
        complete: bool,
    ) -> bool {
        current.is_none_or(|current| {
            current.head_seq < head_seq
                || (current.head_seq == head_seq && complete && !current.complete)
        })
    }

    pub(crate) fn apply(&mut self, deltas: &[ZoneDelta], complete: bool) -> anyhow::Result<()> {
        let mut manifest = None;
        for delta in deltas {
            if delta.parent_seq != self.head_seq {
                anyhow::bail!(
                    "zone delta {} does not follow the cached head {}; run scope workspace sync again",
                    delta.zone_seq,
                    self.head_seq
                );
            }
            if !delta.ops.is_empty() {
                let current = match manifest.take() {
                    Some(manifest) => manifest,
                    None => self.manifest()?,
                };
                manifest = Some(current.apply_delta(delta)?);
            }
            self.head_seq = delta.zone_seq;
            self.complete &= complete;
            self.last_change_id = Some(delta.change_id);
        }
        if let Some(manifest) = manifest {
            self.entries = manifest.into_entries();
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct CachedProvenance {
    frontier: BTreeMap<ZoneId, u64>,
    change_id: ChangeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    policy_digest: Option<String>,
}

fn provenance_key(frontier: &BTreeMap<ZoneId, u64>) -> String {
    frontier
        .keys()
        .map(ZoneId::as_str)
        .collect::<Vec<_>>()
        .join(",")
}

#[derive(Debug, Serialize, Deserialize)]
struct RepoConfigLabels {
    authoritative: bool,
}

pub(crate) struct NativeStore {
    root: PathBuf,
    pub(super) repo_id: String,
    incarnation_id: Option<String>,
}

impl NativeStore {
    pub(crate) fn open(
        base: &Path,
        api_url: &str,
        repo_id: &str,
        incarnation_id: Option<&str>,
    ) -> anyhow::Result<Self> {
        let root = store_root(base, api_url, repo_id, incarnation_id)?;
        fs::create_dir_all(root.join("objects"))
            .with_context(|| format!("create native store {}", root.display()))?;
        fs::create_dir_all(root.join("zones"))?;
        let store = Self {
            root,
            repo_id: repo_id.to_string(),
            incarnation_id: incarnation_id.map(str::to_string),
        };
        store.ensure_format()?;
        Ok(store)
    }

    fn ensure_format(&self) -> anyhow::Result<()> {
        let path = self.root.join("format");
        match fs::read_to_string(&path) {
            Ok(text) => match text
                .trim()
                .parse::<u32>()
                .with_context(|| format!("parse {}", path.display()))?
            {
                STORE_FORMAT => Ok(()),
                other => anyhow::bail!(
                    "native store {} uses format {other}, which this Scope CLI cannot read; upgrade the Scope CLI",
                    self.root.display()
                ),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                write_atomic(&path, format!("{STORE_FORMAT}\n").as_bytes())
            }
            Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
        }
    }

    pub(crate) fn check_incarnation(&self, served: Option<&str>) -> anyhow::Result<()> {
        match (self.incarnation_id.as_deref(), served) {
            (Some(local), Some(served)) if local != served => Err(CliError::conflict(format!(
                "repository was deleted and recreated on the server (incarnation {served}, this checkout has {local}); clone it again with scope clone --native"
            ))
            .into()),
            (Some(_), None) => anyhow::bail!("Scope did not confirm the repository incarnation; retry"),
            _ => Ok(()),
        }
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    fn object_path(&self, id: &ObjectId) -> PathBuf {
        let hex = id.to_hex();
        self.root.join("objects").join(&hex[..2]).join(hex)
    }

    pub(crate) fn has_object(&self, id: &ObjectId) -> bool {
        self.object_path(id).is_file()
    }

    pub(crate) fn put_object(&self, id: &ObjectId, bytes: &[u8]) -> anyhow::Result<bool> {
        if blob_id(bytes) != *id {
            anyhow::bail!("object {id} does not match its BLAKE3 content hash");
        }
        let path = self.object_path(id);
        match fs::read(&path) {
            Ok(stored) if decode_object(id, &stored).is_some() => return Ok(false),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("read object {id} from the native store"));
            }
        }
        write_object(id, &path, bytes)?;
        Ok(true)
    }

    pub(crate) fn read_object(&self, id: &ObjectId) -> anyhow::Result<Vec<u8>> {
        let path = self.object_path(id);
        let stored = match fs::read(&path) {
            Ok(stored) => stored,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                anyhow::bail!("object {id} is missing from the native store")
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("read object {id} from the native store"));
            }
        };
        if let Some(bytes) = decode_object(id, &stored) {
            return Ok(bytes);
        }
        remove_if_present(&path)
            .with_context(|| format!("remove corrupt object {}", path.display()))?;
        anyhow::bail!(
            "stored object {id} was corrupt and has been removed from the native store; run the command again to fetch it from Scope"
        )
    }

    fn zone_path(&self, zone: &ZoneId) -> PathBuf {
        self.root.join("zones").join(format!("{zone}.json"))
    }

    fn provenance_path(&self) -> PathBuf {
        self.root.join("provenance.json")
    }

    pub(crate) fn lock_zones(&self) -> anyhow::Result<File> {
        let path = self.root.join("zones.lock");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .with_context(|| format!("open {}", path.display()))?;
        file.lock()
            .with_context(|| format!("lock {}", path.display()))?;
        Ok(file)
    }

    pub(crate) fn zone_state(&self, zone: &ZoneId) -> anyhow::Result<Option<ZoneState>> {
        read_json(&self.zone_path(zone))
    }

    pub(crate) fn write_zone_state(&self, zone: &ZoneId, state: &ZoneState) -> anyhow::Result<()> {
        write_json(&self.zone_path(zone), state)
    }

    pub(crate) fn update_zone_state<R>(
        &self,
        zone: &ZoneId,
        update: impl FnOnce(Option<ZoneState>) -> anyhow::Result<(Option<ZoneState>, R)>,
    ) -> anyhow::Result<R> {
        let _lock = self.lock_zones()?;
        let current = self.zone_state(zone)?;
        let (next, output) = update(current)?;
        if let Some(state) = next {
            self.write_zone_state(zone, &state)?;
        }
        Ok(output)
    }

    pub(crate) fn record_provenance(
        &self,
        frontier: &BTreeMap<ZoneId, u64>,
        change_id: Option<ChangeId>,
        policy_digest: Option<&str>,
    ) -> anyhow::Result<()> {
        let lock = self.lock_zones()?;
        for (zone, seq) in frontier {
            if self
                .zone_state(zone)?
                .is_none_or(|cached| cached.head_seq != *seq)
            {
                return Ok(());
            }
        }
        self.record_locked(&lock, frontier, change_id, policy_digest)
    }

    pub(super) fn record_locked(
        &self,
        _lock: &File,
        frontier: &BTreeMap<ZoneId, u64>,
        change_id: Option<ChangeId>,
        policy_digest: Option<&str>,
    ) -> anyhow::Result<()> {
        let Some(change_id) = change_id else {
            return Ok(());
        };
        let mut entries = read_json::<BTreeMap<String, CachedProvenance>>(&self.provenance_path())?
            .unwrap_or_default();
        let key = provenance_key(frontier);
        if entries.get(&key).is_none_or(|entry| {
            entry.frontier != *frontier
                || entry.change_id != change_id
                || entry.policy_digest.as_deref() != policy_digest
        }) {
            entries.insert(
                key,
                CachedProvenance {
                    frontier: frontier.clone(),
                    change_id,
                    policy_digest: policy_digest.map(str::to_owned),
                },
            );
            write_json(&self.provenance_path(), &entries)?;
        }
        Ok(())
    }

    pub(crate) fn provenance_for_frontier(
        &self,
        frontier: &BTreeMap<ZoneId, u64>,
    ) -> anyhow::Result<(Option<ChangeId>, Option<String>)> {
        let _lock = self.lock_zones()?;
        let entries = read_json::<BTreeMap<String, CachedProvenance>>(&self.provenance_path())?
            .unwrap_or_default();
        if let Some(found) = entries
            .get(&provenance_key(frontier))
            .filter(|entry| entry.frontier == *frontier)
        {
            return Ok((Some(found.change_id), found.policy_digest.clone()));
        }
        let mut policies = entries
            .values()
            .filter(|entry| {
                frontier
                    .iter()
                    .all(|(zone, head)| entry.frontier.get(zone) == Some(head))
            })
            .filter_map(|entry| entry.policy_digest.as_ref());
        let policy = policies
            .next()
            .filter(|first| policies.all(|other| other == *first))
            .cloned();
        if frontier.len() == 1
            && let Some((zone, head)) = frontier.iter().next()
            && let Some(state) = self.zone_state(zone)?
            && state.head_seq == *head
        {
            return Ok((state.last_change_id, policy));
        }
        Ok((None, policy))
    }

    pub(crate) fn view_zone_states(
        &self,
        views: &Views,
        view: &ViewId,
    ) -> anyhow::Result<BTreeMap<ZoneId, Option<ZoneState>>> {
        views
            .view_zones(view)
            .into_iter()
            .map(|zone| Ok((zone.clone(), self.zone_state(&zone)?)))
            .collect()
    }

    pub(crate) fn repo_config(&self) -> anyhow::Result<Option<RepoConfig>> {
        read_json(&self.root.join("repo-config.json"))
    }

    pub(crate) fn write_repo_config(&self, config: &RepoConfig) -> anyhow::Result<()> {
        write_json(&self.root.join("repo-config.json"), config)
    }

    pub(crate) fn labels_authoritative(&self) -> anyhow::Result<bool> {
        Ok(
            read_json::<RepoConfigLabels>(&self.root.join("repo-config-labels.json"))?
                .is_none_or(|labels| labels.authoritative),
        )
    }

    pub(crate) fn install_repo_config(
        &self,
        config: &RepoConfig,
        authoritative: bool,
    ) -> anyhow::Result<()> {
        let keeps_rules =
            !authoritative && self.repo_config()?.is_some() && self.labels_authoritative()?;
        if keeps_rules {
            return Ok(());
        }
        self.write_repo_config(config)?;
        write_json(
            &self.root.join("repo-config-labels.json"),
            &RepoConfigLabels { authoritative },
        )
    }

    pub(crate) fn refresh_repo_config(
        &self,
        config: &RepoConfig,
        authoritative: bool,
    ) -> anyhow::Result<RepoConfig> {
        if !authoritative
            && self.labels_authoritative()?
            && let Some(mut existing) = self.repo_config()?
        {
            existing.views = config.views().clone();
            if existing.validate().is_ok() {
                self.write_repo_config(&existing)?;
                return Ok(existing);
            }
        }
        self.write_repo_config(config)?;
        write_json(
            &self.root.join("repo-config-labels.json"),
            &RepoConfigLabels { authoritative },
        )?;
        Ok(config.clone())
    }

    pub(crate) fn require_repo_config(&self) -> anyhow::Result<RepoConfig> {
        self.repo_config()?.ok_or_else(|| {
            anyhow::anyhow!(
                "native store {} has no cached repository config; clone again with --native",
                self.root.display()
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{NativeStore, ZoneState};
    use scope_domain::views::ZoneId;
    use scope_vcs::ChangeId;
    use std::collections::BTreeMap;

    #[test]
    fn zone_named_provenance_does_not_collide_with_store_provenance_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = NativeStore::open(
            dir.path(),
            "https://api.example",
            "owner/repo",
            Some("inc-1"),
        )
        .unwrap();
        let zone = ZoneId::parse("provenance").unwrap();
        let change = ChangeId::from_bytes([7; 16]);
        let state = ZoneState {
            head_seq: 3,
            complete: true,
            entries: Vec::new(),
            last_change_id: Some(change),
        };
        store.write_zone_state(&zone, &state).unwrap();
        let frontier = BTreeMap::from([(zone.clone(), 3)]);
        store
            .record_provenance(&frontier, Some(change), Some("verified"))
            .unwrap();
        assert_eq!(store.zone_state(&zone).unwrap(), Some(state));
        assert_eq!(
            store.provenance_for_frontier(&frontier).unwrap(),
            (Some(change), Some("verified".into()))
        );
        let stale = BTreeMap::from([(zone, 2)]);
        assert_eq!(store.provenance_for_frontier(&stale).unwrap(), (None, None));
    }

    #[test]
    fn stores_from_a_newer_cli_format_are_refused_instead_of_misread() {
        let dir = tempfile::tempdir().unwrap();
        let open = || NativeStore::open(dir.path(), "https://api.example", "owner/repo", None);
        let store = open().unwrap();
        let id = scope_vcs::blob_id(b"abc");
        assert!(store.put_object(&id, b"abc").unwrap());
        assert!(!store.put_object(&id, b"abc").unwrap());
        assert_eq!(store.read_object(&id).unwrap(), b"abc");
        std::fs::write(store.root().join("format"), "9\n").unwrap();
        let error = open().err().unwrap().to_string();
        assert!(error.contains("format 9"), "{error}");
    }
}
