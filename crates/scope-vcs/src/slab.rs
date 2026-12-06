use crate::{
    compression::{compress_or_raw, pack},
    error::{VcsError, random_bytes},
    id::ObjectId,
    keys::{SlabKey, TAG_BYTES, ZoneKek},
    slab_format::{
        FrameEntry, SLAB_ID_BYTES, SlabFooter, SlabHeader, SlabIndex, SlabObjectKind,
        SlabObjectLocation, frame_aad, frame_nonce, index_aad, index_nonce, wrap_aad,
    },
};
use scope_domain::views::ZoneId;
use std::collections::BTreeMap;

pub const TARGET_SLAB_BYTES: usize = 16 * 1024 * 1024;
pub const TARGET_FRAME_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SealedSlab {
    pub slab_id: [u8; SLAB_ID_BYTES],
    pub zone: ZoneId,
    pub key_version: u32,
    pub frame_count: u32,
    pub object_count: u32,
    pub bytes: Vec<u8>,
}

pub struct SlabWriter {
    slab_id: [u8; SLAB_ID_BYTES],
    zone: ZoneId,
    key_version: u32,
    key: SlabKey,
    out: Vec<u8>,
    frame: Vec<u8>,
    frame_objects: usize,
    frames: Vec<FrameEntry>,
    objects: BTreeMap<ObjectId, SlabObjectLocation>,
}

impl SlabWriter {
    pub fn new(kek: &ZoneKek) -> Result<Self, VcsError> {
        let slab_id = random_bytes()?;
        let key = SlabKey::generate()?;
        let wrapped_key = key.wrap(kek, &wrap_aad(&slab_id, kek.zone(), kek.key_version()))?;
        let header = SlabHeader {
            slab_id,
            key_version: kek.key_version(),
            wrapped_key,
        };
        Ok(Self {
            slab_id,
            zone: kek.zone().clone(),
            key_version: kek.key_version(),
            key,
            out: header.encode(),
            frame: Vec::with_capacity(TARGET_FRAME_BYTES),
            frame_objects: 0,
            frames: Vec::new(),
            objects: BTreeMap::new(),
        })
    }

    pub fn slab_id(&self) -> [u8; SLAB_ID_BYTES] {
        self.slab_id
    }

    pub fn contains(&self, id: &ObjectId) -> bool {
        self.objects.contains_key(id)
    }

    pub fn object_count(&self) -> usize {
        self.objects.len()
    }

    pub fn pending_bytes(&self) -> usize {
        self.out.len() + self.frame.len()
    }

    pub fn should_seal(&self) -> bool {
        self.pending_bytes() >= TARGET_SLAB_BYTES
    }

    pub fn append(
        &mut self,
        kind: SlabObjectKind,
        id: ObjectId,
        payload: &[u8],
    ) -> Result<bool, VcsError> {
        if self.objects.contains_key(&id) {
            return Ok(false);
        }
        let length =
            u32::try_from(payload.len()).map_err(|_| VcsError::Malformed("slab object size"))?;
        let offset_in_frame =
            u32::try_from(self.frame.len()).map_err(|_| VcsError::Malformed("slab frame size"))?;
        let frame_index = u32::try_from(self.frames.len())
            .map_err(|_| VcsError::Malformed("slab frame count"))?;
        self.frame.extend_from_slice(payload);
        self.frame_objects += 1;
        self.objects.insert(
            id,
            SlabObjectLocation {
                frame_index,
                offset_in_frame,
                length,
                kind,
            },
        );
        if self.frame.len() >= TARGET_FRAME_BYTES {
            self.flush_frame()?;
        }
        Ok(true)
    }

    fn flush_frame(&mut self) -> Result<(), VcsError> {
        if self.frame.is_empty() && self.frame_objects == 0 {
            return Ok(());
        }
        let frame_index = u32::try_from(self.frames.len())
            .map_err(|_| VcsError::Malformed("slab frame count"))?;
        let raw_len =
            u32::try_from(self.frame.len()).map_err(|_| VcsError::Malformed("slab frame size"))?;
        let (encoding, stored) = compress_or_raw(&self.frame)?;
        let ciphertext = self.key.seal(
            frame_nonce(frame_index),
            &frame_aad(&self.slab_id, frame_index, encoding),
            &stored,
            "slab frame",
        )?;
        self.frames.push(FrameEntry {
            offset: self.out.len() as u64,
            stored_len: u32::try_from(ciphertext.len())
                .map_err(|_| VcsError::Malformed("slab frame size"))?,
            raw_len,
            encoding,
        });
        self.out.extend_from_slice(&ciphertext);
        self.frame.clear();
        self.frame_objects = 0;
        Ok(())
    }

    pub fn seal(mut self) -> Result<SealedSlab, VcsError> {
        self.flush_frame()?;
        let frame_count = u32::try_from(self.frames.len())
            .map_err(|_| VcsError::Malformed("slab frame count"))?;
        let object_count = u32::try_from(self.objects.len())
            .map_err(|_| VcsError::Malformed("slab object count"))?;
        let index = SlabIndex {
            frames: std::mem::take(&mut self.frames),
            objects: std::mem::take(&mut self.objects).into_iter().collect(),
        };
        let plaintext = pack(&index.encode())?;
        let footer = SlabFooter {
            index_offset: self.out.len() as u64,
            index_len: u32::try_from(plaintext.len() + TAG_BYTES)
                .map_err(|_| VcsError::Malformed("slab index size"))?,
            frame_count,
            object_count,
        };
        let ciphertext = self.key.seal(
            index_nonce(),
            &index_aad(&self.slab_id, &footer),
            &plaintext,
            "slab index",
        )?;
        self.out.extend_from_slice(&ciphertext);
        self.out.extend_from_slice(&footer.encode());
        Ok(SealedSlab {
            slab_id: self.slab_id,
            zone: self.zone,
            key_version: self.key_version,
            frame_count,
            object_count,
            bytes: self.out,
        })
    }
}
