use crate::{
    codec::ByteWriter,
    error::{VcsError, random_bytes},
    id::KEK_CONTEXT,
};
use chacha20poly1305::{
    ChaCha20Poly1305, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use scope_domain::views::ZoneId;
use std::{collections::BTreeMap, fmt};

pub(crate) const KEY_BYTES: usize = 32;
pub(crate) const NONCE_BYTES: usize = 12;
pub(crate) const TAG_BYTES: usize = 16;
pub(crate) const WRAPPED_KEY_BYTES: usize = KEY_BYTES + TAG_BYTES;
pub(crate) const MASTER_CONTEXT: &str = "scope/vcs/master/v1";
pub(crate) const STORAGE_PATH_CONTEXT: &str = "scope/vcs/storage-path/v1";

pub struct MasterKey {
    bytes: [u8; KEY_BYTES],
    key_version: u32,
}

impl MasterKey {
    pub fn new(bytes: [u8; KEY_BYTES], key_version: u32) -> Self {
        Self { bytes, key_version }
    }

    pub fn derive_from_root(root: &[u8], key_version: u32) -> Self {
        Self::new(blake3::derive_key(MASTER_CONTEXT, root), key_version)
    }

    pub fn key_version(&self) -> u32 {
        self.key_version
    }
}

impl fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MasterKey")
            .field("key_version", &self.key_version)
            .finish_non_exhaustive()
    }
}

pub struct MasterKeyRing {
    active: MasterKey,
    readers: BTreeMap<u32, MasterKey>,
}

impl MasterKeyRing {
    pub fn new(
        active_version: u32,
        keys: impl IntoIterator<Item = MasterKey>,
    ) -> Result<Self, VcsError> {
        let mut readers = BTreeMap::new();
        for key in keys {
            if !(1..=i16::MAX as u32).contains(&key.key_version) {
                return Err(VcsError::Malformed("native key version"));
            }
            if readers.insert(key.key_version, key).is_some() {
                return Err(VcsError::Malformed("duplicate native key version"));
            }
        }
        let active = readers
            .remove(&active_version)
            .ok_or(VcsError::Malformed("missing active native key"))?;
        Ok(Self { active, readers })
    }

    pub fn get(&self, version: u32) -> Option<&MasterKey> {
        if version == self.active.key_version {
            Some(&self.active)
        } else {
            self.readers.get(&version)
        }
    }

    pub fn versions(&self) -> Vec<u32> {
        let mut versions = self.readers.keys().copied().collect::<Vec<_>>();
        versions.push(self.active.key_version());
        versions.sort_unstable();
        versions
    }

    pub fn active(&self) -> &MasterKey {
        &self.active
    }
}

pub struct ZoneKek {
    key: [u8; KEY_BYTES],
    key_version: u32,
    zone: ZoneId,
}

impl ZoneKek {
    pub(crate) fn key(&self) -> &[u8; KEY_BYTES] {
        &self.key
    }

    pub fn zone(&self) -> &ZoneId {
        &self.zone
    }

    pub fn key_version(&self) -> u32 {
        self.key_version
    }
}

impl fmt::Debug for ZoneKek {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ZoneKek")
            .field("zone", &self.zone)
            .field("key_version", &self.key_version)
            .finish_non_exhaustive()
    }
}

pub fn derive_zone_kek(
    master: &MasterKey,
    repo_id: &str,
    incarnation_id: &str,
    zone: &ZoneId,
) -> ZoneKek {
    let mut material = ByteWriter::with_capacity(128);
    material
        .u32(master.key_version)
        .sized(&master.bytes)
        .sized(repo_id.as_bytes())
        .sized(incarnation_id.as_bytes())
        .sized(zone.as_str().as_bytes());
    ZoneKek {
        key: blake3::derive_key(KEK_CONTEXT, &material.finish()),
        key_version: master.key_version,
        zone: zone.clone(),
    }
}

pub fn slab_storage_key(
    repo_id: &str,
    incarnation_id: &str,
    zone: &ZoneId,
    slab_id_hex: &str,
) -> String {
    let repo = repo_id.as_bytes();
    let incarnation = incarnation_id.as_bytes();
    let repo_hash = storage_path_hash(&[repo]);
    let incarnation_hash = storage_path_hash(&[repo, incarnation]);
    let zone_hash = storage_path_hash(&[repo, incarnation, zone.as_str().as_bytes()]);
    format!("vcs/slabs/v1/{repo_hash}/{incarnation_hash}/{zone_hash}/{slab_id_hex}.slab")
}

fn storage_path_hash(parts: &[&[u8]]) -> String {
    let mut material = ByteWriter::with_capacity(64);
    for part in parts {
        material.sized(part);
    }
    let digest = blake3::derive_key(STORAGE_PATH_CONTEXT, &material.finish());
    hex::encode(&digest[..16])
}

#[derive(Clone, Copy)]
pub(crate) struct WrappedSlabKey {
    pub(crate) ciphertext: [u8; WRAPPED_KEY_BYTES],
    pub(crate) nonce: [u8; NONCE_BYTES],
}

impl WrappedSlabKey {
    pub(crate) fn encode(&self) -> [u8; WRAPPED_KEY_BYTES + NONCE_BYTES] {
        let mut out = [0_u8; WRAPPED_KEY_BYTES + NONCE_BYTES];
        out[..WRAPPED_KEY_BYTES].copy_from_slice(&self.ciphertext);
        out[WRAPPED_KEY_BYTES..].copy_from_slice(&self.nonce);
        out
    }

    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, VcsError> {
        if bytes.len() != WRAPPED_KEY_BYTES + NONCE_BYTES {
            return Err(VcsError::Malformed("wrapped slab key"));
        }
        let mut ciphertext = [0_u8; WRAPPED_KEY_BYTES];
        let mut nonce = [0_u8; NONCE_BYTES];
        ciphertext.copy_from_slice(&bytes[..WRAPPED_KEY_BYTES]);
        nonce.copy_from_slice(&bytes[WRAPPED_KEY_BYTES..]);
        Ok(Self { ciphertext, nonce })
    }
}

pub(crate) struct SlabKey([u8; KEY_BYTES]);

impl SlabKey {
    pub(crate) fn generate() -> Result<Self, VcsError> {
        random_bytes().map(Self)
    }

    pub(crate) fn wrap(&self, kek: &ZoneKek, aad: &[u8]) -> Result<WrappedSlabKey, VcsError> {
        let nonce = random_bytes()?;
        let sealed = seal(&kek.key, nonce, aad, &self.0, "slab key")?;
        let mut ciphertext = [0_u8; WRAPPED_KEY_BYTES];
        if sealed.len() != WRAPPED_KEY_BYTES {
            return Err(VcsError::Integrity("wrapped slab key length"));
        }
        ciphertext.copy_from_slice(&sealed);
        Ok(WrappedSlabKey { ciphertext, nonce })
    }

    pub(crate) fn unwrap(
        kek: &ZoneKek,
        wrapped: &WrappedSlabKey,
        aad: &[u8],
    ) -> Result<Self, VcsError> {
        let opened = open(
            &kek.key,
            wrapped.nonce,
            aad,
            &wrapped.ciphertext,
            "slab key",
        )?;
        let mut key = [0_u8; KEY_BYTES];
        if opened.len() != KEY_BYTES {
            return Err(VcsError::Authentication("slab key"));
        }
        key.copy_from_slice(&opened);
        Ok(Self(key))
    }

    pub(crate) fn seal(
        &self,
        nonce: [u8; NONCE_BYTES],
        aad: &[u8],
        plaintext: &[u8],
        what: &'static str,
    ) -> Result<Vec<u8>, VcsError> {
        seal(&self.0, nonce, aad, plaintext, what)
    }

    pub(crate) fn open(
        &self,
        nonce: [u8; NONCE_BYTES],
        aad: &[u8],
        ciphertext: &[u8],
        what: &'static str,
    ) -> Result<Vec<u8>, VcsError> {
        open(&self.0, nonce, aad, ciphertext, what)
    }
}

pub(crate) fn seal(
    key: &[u8; KEY_BYTES],
    nonce: [u8; NONCE_BYTES],
    aad: &[u8],
    plaintext: &[u8],
    what: &'static str,
) -> Result<Vec<u8>, VcsError> {
    ChaCha20Poly1305::new(&(*key).into())
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| VcsError::Integrity(what))
}

pub(crate) fn open(
    key: &[u8; KEY_BYTES],
    nonce: [u8; NONCE_BYTES],
    aad: &[u8],
    ciphertext: &[u8],
    what: &'static str,
) -> Result<Vec<u8>, VcsError> {
    ChaCha20Poly1305::new(&(*key).into())
        .decrypt(
            &Nonce::from(nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| VcsError::Authentication(what))
}
