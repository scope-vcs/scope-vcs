use crate::{
    compression::{FrameEncoding, decode, unpack},
    error::VcsError,
    id::ObjectId,
    keys::{SlabKey, ZoneKek},
    slab_format::{
        FOOTER_BYTES, FrameEntry, HEADER_BYTES, SLAB_ID_BYTES, SlabFooter, SlabHeader, SlabIndex,
        SlabObjectKind, SlabObjectLocation, frame_aad, frame_nonce, index_aad, index_nonce,
        wrap_aad,
    },
};
use std::collections::BTreeMap;

pub trait SlabSource {
    fn total_len(&self) -> Result<u64, VcsError>;
    fn read_range(&self, offset: u64, len: usize) -> Result<Vec<u8>, VcsError>;
}

impl SlabSource for [u8] {
    fn total_len(&self) -> Result<u64, VcsError> {
        Ok(self.len() as u64)
    }

    fn read_range(&self, offset: u64, len: usize) -> Result<Vec<u8>, VcsError> {
        let start = usize::try_from(offset).map_err(|_| VcsError::Malformed("slab range"))?;
        start
            .checked_add(len)
            .and_then(|end| self.get(start..end))
            .map(<[u8]>::to_vec)
            .ok_or(VcsError::Malformed("slab range"))
    }
}

pub struct SlabReader<'s, S: SlabSource + ?Sized> {
    source: &'s S,
    slab_id: [u8; SLAB_ID_BYTES],
    key: SlabKey,
    frames: Vec<FrameEntry>,
    objects: Vec<(ObjectId, SlabObjectLocation)>,
}

impl<'s, S: SlabSource + ?Sized> SlabReader<'s, S> {
    pub fn open(source: &'s S, kek: &ZoneKek) -> Result<Self, VcsError> {
        let total = source.total_len()?;
        let minimum = (HEADER_BYTES + FOOTER_BYTES) as u64;
        if total < minimum {
            return Err(VcsError::Malformed("slab length"));
        }
        let header = SlabHeader::decode(&source.read_range(0, HEADER_BYTES)?)?;
        if header.key_version != kek.key_version() {
            return Err(VcsError::Authentication("slab key version"));
        }
        let key = SlabKey::unwrap(
            kek,
            &header.wrapped_key,
            &wrap_aad(&header.slab_id, kek.zone(), header.key_version),
        )?;
        let footer_offset = total - FOOTER_BYTES as u64;
        let footer = SlabFooter::decode(&source.read_range(footer_offset, FOOTER_BYTES)?)?;
        if footer.index_offset.checked_add(u64::from(footer.index_len)) != Some(footer_offset)
            || footer.index_offset < HEADER_BYTES as u64
        {
            return Err(VcsError::Malformed("slab footer"));
        }
        let sealed_index = source.read_range(footer.index_offset, footer.index_len as usize)?;
        let plaintext = key.open(
            index_nonce(),
            &index_aad(&header.slab_id, &footer),
            &sealed_index,
            "slab index",
        )?;
        let index = SlabIndex::decode(&unpack(&plaintext)?)?;
        validate_index(&index, &footer)?;
        Ok(Self {
            source,
            slab_id: header.slab_id,
            key,
            frames: index.frames,
            objects: index.objects,
        })
    }

    pub fn slab_id(&self) -> [u8; SLAB_ID_BYTES] {
        self.slab_id
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn frame_is_compressed(&self, frame_index: usize) -> Option<bool> {
        self.frames
            .get(frame_index)
            .map(|frame| frame.encoding == FrameEncoding::Zstd)
    }

    pub fn objects(&self) -> impl Iterator<Item = (&ObjectId, &SlabObjectLocation)> {
        self.objects.iter().map(|(id, location)| (id, location))
    }

    pub fn locate(&self, id: &ObjectId) -> Option<SlabObjectLocation> {
        self.objects
            .binary_search_by(|(candidate, _)| candidate.cmp(id))
            .ok()
            .map(|position| self.objects[position].1)
    }

    pub fn read_object(
        &self,
        id: &ObjectId,
    ) -> Result<Option<(SlabObjectKind, Vec<u8>)>, VcsError> {
        let Some(location) = self.locate(id) else {
            return Ok(None);
        };
        let frame = self.read_frame(location.frame_index)?;
        Ok(Some((location.kind, slice_object(&frame, &location)?)))
    }

    pub fn read_objects(
        &self,
        ids: &[ObjectId],
    ) -> Result<BTreeMap<ObjectId, (SlabObjectKind, Vec<u8>)>, VcsError> {
        let mut by_frame = BTreeMap::<u32, Vec<(ObjectId, SlabObjectLocation)>>::new();
        for id in ids {
            if let Some(location) = self.locate(id) {
                by_frame
                    .entry(location.frame_index)
                    .or_default()
                    .push((*id, location));
            }
        }
        let mut objects = BTreeMap::new();
        for (frame_index, located) in by_frame {
            let frame = self.read_frame(frame_index)?;
            for (id, location) in located {
                objects.insert(id, (location.kind, slice_object(&frame, &location)?));
            }
        }
        Ok(objects)
    }

    pub fn read_frame(&self, frame_index: u32) -> Result<Vec<u8>, VcsError> {
        let frame = self
            .frames
            .get(frame_index as usize)
            .ok_or(VcsError::Malformed("slab frame index"))?;
        let sealed = self
            .source
            .read_range(frame.offset, frame.stored_len as usize)?;
        let stored = self.key.open(
            frame_nonce(frame_index),
            &frame_aad(&self.slab_id, frame_index, frame.encoding),
            &sealed,
            "slab frame",
        )?;
        decode(frame.encoding, &stored, frame.raw_len as usize)
    }

    pub fn verify_all(&self) -> Result<usize, VcsError> {
        let mut verified = 0;
        for frame_index in 0..self.frames.len() {
            let index =
                u32::try_from(frame_index).map_err(|_| VcsError::Malformed("slab frame index"))?;
            verified += self.read_frame(index)?.len();
        }
        Ok(verified)
    }
}

fn slice_object(frame: &[u8], location: &SlabObjectLocation) -> Result<Vec<u8>, VcsError> {
    let start = location.offset_in_frame as usize;
    frame
        .get(start..start + location.length as usize)
        .map(<[u8]>::to_vec)
        .ok_or(VcsError::Malformed("slab object location"))
}

fn validate_index(index: &SlabIndex, footer: &SlabFooter) -> Result<(), VcsError> {
    if index.frames.len() != footer.frame_count as usize
        || index.objects.len() != footer.object_count as usize
    {
        return Err(VcsError::Integrity("slab index counts"));
    }
    let mut expected_offset = HEADER_BYTES as u64;
    for frame in &index.frames {
        if frame.offset != expected_offset {
            return Err(VcsError::Integrity("slab frame layout"));
        }
        expected_offset += u64::from(frame.stored_len);
    }
    if expected_offset != footer.index_offset {
        return Err(VcsError::Integrity("slab frame layout"));
    }
    if index.objects.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
        return Err(VcsError::Integrity("slab index order"));
    }
    for (_, location) in &index.objects {
        let frame = index
            .frames
            .get(location.frame_index as usize)
            .ok_or(VcsError::Integrity("slab object frame"))?;
        let end = u64::from(location.offset_in_frame) + u64::from(location.length);
        if end > u64::from(frame.raw_len) {
            return Err(VcsError::Integrity("slab object bounds"));
        }
    }
    Ok(())
}
