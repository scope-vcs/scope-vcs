use super::{
    fsio::{read_json, seal_read_only, set_mode, temp_sibling, write_json},
    paths::store_root,
};
use crate::error::CliError;
use anyhow::Context;
use scope_domain::{
    repo_config::RepoConfig,
    views::{ViewId, Views, ZoneId},
};
use scope_vcs::{FileMode, ObjectId, ZoneDelta, ZoneEntry, ZoneManifest, blob_id};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

fn remove_if_present(path: &Path) -> io::Result<()> {
    set_mode(path, FileMode::Regular).ok();
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        Ok(()) | Err(_) => Ok(()),
    }
}

fn verified_object(id: &ObjectId, path: &Path) -> anyhow::Result<bool> {
    match fs::read(path) {
        Ok(bytes) => Ok(blob_id(&bytes) == *id),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("read object {id} from the native store")),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneState {
    pub head_seq: u64,
    pub complete: bool,
    pub entries: Vec<ZoneEntry>,
}

impl ZoneState {
    pub fn manifest(&self) -> anyhow::Result<ZoneManifest> {
        ZoneManifest::from_entries(self.entries.clone()).context("read cached zone manifest")
    }

    pub fn from_manifest(head_seq: u64, complete: bool, manifest: ZoneManifest) -> Self {
        Self {
            head_seq,
            complete,
            entries: manifest.into_entries(),
        }
    }

    pub fn should_replace_with(current: Option<&Self>, head_seq: u64, complete: bool) -> bool {
        current.is_none_or(|current| {
            current.head_seq < head_seq
                || (current.head_seq == head_seq && complete && !current.complete)
        })
    }

    pub fn apply(&mut self, delta: &ZoneDelta, complete: bool) -> anyhow::Result<()> {
        if delta.parent_seq != self.head_seq {
            anyhow::bail!(
                "zone delta {} does not follow the cached head {}; run scope workspace sync again",
                delta.zone_seq,
                self.head_seq
            );
        }
        if !delta.ops.is_empty() {
            let next = self.manifest()?.apply_delta(delta)?;
            self.entries = next.into_entries();
        }
        self.head_seq = delta.zone_seq;
        self.complete &= complete;
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct RepoConfigLabels {
    authoritative: bool,
}

pub struct NativeStore {
    root: PathBuf,
    incarnation_id: Option<String>,
}

impl NativeStore {
    pub fn open(
        base: &Path,
        api_url: &str,
        repo_id: &str,
        incarnation_id: Option<&str>,
    ) -> anyhow::Result<Self> {
        let root = store_root(base, api_url, repo_id, incarnation_id)?;
        fs::create_dir_all(root.join("objects"))
            .with_context(|| format!("create native store {}", root.display()))?;
        fs::create_dir_all(root.join("zones"))?;
        Ok(Self {
            root,
            incarnation_id: incarnation_id.map(str::to_string),
        })
    }

    pub fn check_incarnation(&self, served: Option<&str>) -> anyhow::Result<()> {
        match (self.incarnation_id.as_deref(), served) {
            (Some(local), Some(served)) if local != served => Err(CliError::conflict(format!(
                "repository was deleted and recreated on the server (incarnation {served}, this checkout has {local}); clone it again with scope clone --native"
            ))
            .into()),
            _ => Ok(()),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn object_path(&self, id: &ObjectId) -> PathBuf {
        let hex = id.to_hex();
        self.root.join("objects").join(&hex[..2]).join(hex)
    }

    pub fn has_object(&self, id: &ObjectId) -> bool {
        self.object_path(id).is_file()
    }

    pub fn put_object(&self, id: &ObjectId, bytes: &[u8]) -> anyhow::Result<bool> {
        if blob_id(bytes) != *id {
            anyhow::bail!("object {id} does not match its BLAKE3 content hash");
        }
        let path = self.object_path(id);
        if verified_object(id, &path)? {
            return Ok(false);
        }
        let parent = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("object path has no parent"))?;
        fs::create_dir_all(parent)?;
        let temp = temp_sibling(&path)?;
        let written = fs::write(&temp, bytes)
            .and_then(|()| seal_read_only(&temp))
            .and_then(|()| remove_if_present(&path))
            .and_then(|()| fs::rename(&temp, &path));
        if written.is_err() {
            fs::remove_file(&temp).ok();
        }
        written.with_context(|| format!("store object {id}"))?;
        Ok(true)
    }

    pub fn read_object(&self, id: &ObjectId) -> anyhow::Result<Vec<u8>> {
        let path = self.object_path(id);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                anyhow::bail!("object {id} is missing from the native store")
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("read object {id} from the native store"));
            }
        };
        if blob_id(&bytes) != *id {
            remove_if_present(&path)
                .with_context(|| format!("remove corrupt object {}", path.display()))?;
            anyhow::bail!(
                "stored object {id} was corrupt and has been removed from the native store; run the command again to fetch it from Scope"
            );
        }
        Ok(bytes)
    }

    fn zone_path(&self, zone: &ZoneId) -> PathBuf {
        self.root.join("zones").join(format!("{zone}.json"))
    }

    pub fn zone_state(&self, zone: &ZoneId) -> anyhow::Result<Option<ZoneState>> {
        read_json(&self.zone_path(zone))
    }

    pub fn write_zone_state(&self, zone: &ZoneId, state: &ZoneState) -> anyhow::Result<()> {
        write_json(&self.zone_path(zone), state)
    }

    pub fn view_zone_states(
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

    pub fn frontier(&self, views: &Views, view: &ViewId) -> anyhow::Result<BTreeMap<ZoneId, u64>> {
        Ok(self
            .view_zone_states(views, view)?
            .into_iter()
            .filter_map(|(zone, state)| state.map(|state| (zone, state.head_seq)))
            .collect())
    }

    pub fn repo_config(&self) -> anyhow::Result<Option<RepoConfig>> {
        read_json(&self.root.join("repo-config.json"))
    }

    pub fn write_repo_config(&self, config: &RepoConfig) -> anyhow::Result<()> {
        write_json(&self.root.join("repo-config.json"), config)
    }

    pub fn labels_authoritative(&self) -> anyhow::Result<bool> {
        Ok(
            read_json::<RepoConfigLabels>(&self.root.join("repo-config-labels.json"))?
                .is_none_or(|labels| labels.authoritative),
        )
    }

    pub fn install_repo_config(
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

    pub fn refresh_repo_config(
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

    pub fn require_repo_config(&self) -> anyhow::Result<RepoConfig> {
        self.repo_config()?.ok_or_else(|| {
            anyhow::anyhow!(
                "native store {} has no cached repository config; clone again with --native",
                self.root.display()
            )
        })
    }
}
