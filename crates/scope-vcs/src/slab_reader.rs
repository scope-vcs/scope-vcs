use crate::{
    compression::{decode, unpack},
    error::VcsError,
    id::{ObjectId, blob_id},
    keys::{SlabKey, TAG_BYTES, ZoneKek},
    slab_format::{
        FOOTER_BYTES, FrameEntry, HEADER_BYTES, SLAB_ID_BYTES, SlabFooter, SlabHeader, SlabIndex,
        SlabObjectLocation, frame_aad, frame_nonce, index_aad, index_nonce, wrap_aad,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

const MAX_FRAME_RANGES: usize = 8;

fn read_range(bytes: &[u8], offset: u64, len: usize) -> Result<&[u8], VcsError> {
    let start = usize::try_from(offset).map_err(|_| VcsError::Malformed("slab range"))?;
    start
        .checked_add(len)
        .and_then(|end| bytes.get(start..end))
        .ok_or(VcsError::Malformed("slab range"))
}

pub struct SlabLayout {
    slab_id: [u8; SLAB_ID_BYTES],
    key: SlabKey,
    footer: SlabFooter,
}

impl SlabLayout {
    pub const HEADER_LEN: u64 = HEADER_BYTES as u64;
    pub const FOOTER_LEN: u64 = FOOTER_BYTES as u64;

    pub fn key_version(bytes: &[u8]) -> Result<u32, VcsError> {
        Ok(SlabHeader::decode(read_range(bytes, 0, HEADER_BYTES)?)?.key_version)
    }

    pub fn open(header: &[u8], footer: &[u8], total: u64, kek: &ZoneKek) -> Result<Self, VcsError> {
        let header = SlabHeader::decode(header)?;
        if header.key_version != kek.key_version() {
            return Err(VcsError::Authentication("slab key version"));
        }
        let key = SlabKey::unwrap(
            kek,
            &header.wrapped_key,
            &wrap_aad(&header.slab_id, kek.zone(), header.key_version),
        )?;
        let footer = SlabFooter::decode(footer)?;
        if footer.index_offset < Self::HEADER_LEN
            || footer.index_len < TAG_BYTES as u32
            || footer
                .index_offset
                .checked_add(u64::from(footer.index_len))
                .and_then(|end| end.checked_add(Self::FOOTER_LEN))
                != Some(total)
        {
            return Err(VcsError::Malformed("slab footer"));
        }
        Ok(Self {
            slab_id: header.slab_id,
            key,
            footer,
        })
    }

    pub fn index_range(&self) -> Range<u64> {
        self.footer.index_offset..self.footer.index_offset + u64::from(self.footer.index_len)
    }

    pub fn open_index(self, sealed_index: &[u8]) -> Result<SlabDirectory, VcsError> {
        if sealed_index.len() != self.footer.index_len as usize {
            return Err(VcsError::Malformed("slab index length"));
        }
        let plaintext = self.key.open(
            index_nonce(),
            &index_aad(&self.slab_id, &self.footer),
            sealed_index,
            "slab index",
        )?;
        let index = SlabIndex::decode(&unpack(&plaintext)?)?;
        validate_index(&index, &self.footer)?;
        Ok(SlabDirectory {
            slab_id: self.slab_id,
            key: self.key,
            frames: index.frames,
            objects: index.objects,
        })
    }
}

pub struct SlabDirectory {
    slab_id: [u8; SLAB_ID_BYTES],
    key: SlabKey,
    frames: Vec<FrameEntry>,
    objects: Vec<(ObjectId, SlabObjectLocation)>,
}

impl SlabDirectory {
    pub fn slab_id(&self) -> [u8; SLAB_ID_BYTES] {
        self.slab_id
    }

    pub fn memory_bytes(&self) -> usize {
        size_of_val(self)
            + size_of_val(self.frames.as_slice())
            + size_of_val(self.objects.as_slice())
    }

    pub fn locate(&self, id: &ObjectId) -> Option<SlabObjectLocation> {
        self.objects
            .binary_search_by(|(candidate, _)| candidate.cmp(id))
            .ok()
            .map(|position| self.objects[position].1)
    }

    fn required(&self, id: &ObjectId) -> Result<SlabObjectLocation, VcsError> {
        self.locate(id).ok_or(VcsError::MissingObject(*id))
    }

    pub fn frame_ranges(&self, ids: &[ObjectId]) -> Result<Option<Vec<Range<u64>>>, VcsError> {
        let mut selected = BTreeSet::new();
        for id in ids {
            selected.insert(self.required(id)?.frame_index);
        }
        let selected_count = selected.len();
        if selected_count == self.frames.len() {
            return Ok(None);
        }
        let mut ranges: Vec<Range<u64>> = Vec::new();
        for index in selected {
            let frame = self.frames[index as usize];
            let end = frame.offset + u64::from(frame.stored_len);
            if let Some(previous) = ranges.last_mut()
                && previous.end == frame.offset
            {
                previous.end = end;
            } else {
                ranges.push(frame.offset..end);
            }
        }
        let selected_bytes: u64 = ranges.iter().map(|range| range.end - range.start).sum();
        let frame_bytes = self.frames.last().map_or(0, |last| {
            last.offset + u64::from(last.stored_len) - SlabLayout::HEADER_LEN
        });
        let dense = selected_count > 1 && selected_bytes >= frame_bytes.div_ceil(2);
        Ok((!dense && ranges.len() <= MAX_FRAME_RANGES).then_some(ranges))
    }

    fn read_frame(
        &self,
        index: u32,
        chunks: &[(u64, impl AsRef<[u8]>)],
    ) -> Result<Vec<u8>, VcsError> {
        let frame = self.frames[index as usize];
        let (start, bytes) = chunks
            .iter()
            .rev()
            .find(|(offset, _)| *offset <= frame.offset)
            .ok_or(VcsError::Malformed("slab range"))?;
        let sealed = read_range(
            bytes.as_ref(),
            frame.offset - start,
            frame.stored_len as usize,
        )?;
        let stored = self.key.open(
            frame_nonce(index),
            &frame_aad(&self.slab_id, index, frame.encoding),
            sealed,
            "slab frame",
        )?;
        decode(frame.encoding, &stored, frame.raw_len as usize)
    }

    pub fn read_objects(
        &self,
        ids: &[ObjectId],
        chunks: &[(u64, impl AsRef<[u8]>)],
    ) -> Result<BTreeMap<ObjectId, Vec<u8>>, VcsError> {
        let mut by_frame = BTreeMap::<u32, Vec<_>>::new();
        for id in ids {
            let location = self.required(id)?;
            by_frame
                .entry(location.frame_index)
                .or_default()
                .push((*id, location));
        }
        let mut objects = BTreeMap::new();
        for (index, located) in by_frame {
            let raw = self.read_frame(index, chunks)?;
            for (id, location) in located {
                let payload = slice_object(&raw, &location)?;
                if blob_id(&payload) != id {
                    return Err(VcsError::Integrity("slab blob"));
                }
                objects.insert(id, payload);
            }
        }
        Ok(objects)
    }
}

pub struct SlabReader<'a> {
    bytes: &'a [u8],
    directory: SlabDirectory,
}

impl<'a> SlabReader<'a> {
    pub fn open(bytes: &'a [u8], kek: &ZoneKek) -> Result<Self, VcsError> {
        let total = bytes.len() as u64;
        let footer_offset = total
            .checked_sub(SlabLayout::FOOTER_LEN)
            .ok_or(VcsError::Malformed("slab length"))?;
        let layout = SlabLayout::open(
            read_range(bytes, 0, HEADER_BYTES)?,
            read_range(bytes, footer_offset, FOOTER_BYTES)?,
            total,
            kek,
        )?;
        let sealed_index = read_range(
            bytes,
            layout.footer.index_offset,
            layout.footer.index_len as usize,
        )?;
        Ok(Self {
            bytes,
            directory: layout.open_index(sealed_index)?,
        })
    }

    pub fn slab_id(&self) -> [u8; SLAB_ID_BYTES] {
        self.directory.slab_id()
    }

    pub fn into_directory(self) -> SlabDirectory {
        self.directory
    }

    pub fn locate(&self, id: &ObjectId) -> Option<SlabObjectLocation> {
        self.directory.locate(id)
    }

    pub fn visit_blobs(&self, mut visit: impl FnMut(ObjectId, &[u8])) -> Result<(), VcsError> {
        let mut members = self.directory.objects.clone();
        members.sort_unstable_by_key(|(_, location)| {
            (
                location.frame_index,
                location.offset_in_frame,
                location.length,
            )
        });
        let mut members = members.into_iter().peekable();
        for index in 0..self.directory.frames.len() as u32 {
            let frame = self.directory.read_frame(index, &[(0, self.bytes)])?;
            let mut offset = 0;
            while let Some((id, location)) = members.next_if(|(_, loc)| loc.frame_index == index) {
                if location.offset_in_frame as usize != offset {
                    return Err(VcsError::Integrity("slab object layout"));
                }
                let end = offset + location.length as usize;
                visit(id, &frame[offset..end]);
                offset = end;
            }
            if offset != frame.len() {
                return Err(VcsError::Integrity("slab frame coverage"));
            }
        }
        Ok(())
    }

    pub fn read_object(&self, id: &ObjectId) -> Result<Option<Vec<u8>>, VcsError> {
        if self.locate(id).is_none() {
            return Ok(None);
        }
        Ok(self.read_objects(&[*id])?.remove(id))
    }

    pub fn read_objects(&self, ids: &[ObjectId]) -> Result<BTreeMap<ObjectId, Vec<u8>>, VcsError> {
        self.directory.read_objects(ids, &[(0, self.bytes)])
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
        if frame.offset != expected_offset || frame.stored_len < TAG_BYTES as u32 {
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
