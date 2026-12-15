use crate::{
    compression::{FrameEncoding, decode, unpack},
    error::VcsError,
    id::{ObjectId, blob_id},
    keys::{SlabKey, TAG_BYTES, WrappedSlabKey, ZoneKek},
    slab_format::{
        FOOTER_BYTES, FrameEntry, HEADER_BYTES, SLAB_ID_BYTES, SlabFooter, SlabHeader, SlabIndex,
        SlabObjectLocation, WRAPPED_SLAB_KEY_BYTES, encode_frame_table, frame_aad, frame_nonce,
        index_aad, index_nonce, wrap_aad,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::Arc,
};

const MAX_FRAME_RANGES: usize = 8;

#[derive(Clone)]
pub struct AuthenticatedFrame {
    encoding: FrameEncoding,
    stored: Arc<[u8]>,
    raw_len: u32,
}

impl AuthenticatedFrame {
    pub fn memory_bytes(&self) -> usize {
        size_of_val(self) + self.stored.len()
    }

    fn decode(&self) -> Result<Vec<u8>, VcsError> {
        decode(self.encoding, &self.stored, self.raw_len as usize)
    }

    pub fn read_objects(
        &self,
        located: &[(ObjectId, SlabObjectLocation)],
    ) -> Result<BTreeMap<ObjectId, Vec<u8>>, VcsError> {
        for (_, location) in located {
            let end = u64::from(location.offset_in_frame) + u64::from(location.length);
            if end > u64::from(self.raw_len) {
                return Err(VcsError::Integrity("slab object bounds"));
            }
        }
        let raw = self.decode()?;
        let mut objects = BTreeMap::new();
        for &(id, location) in located {
            let payload = slice_object(&raw, &location)?;
            if blob_id(&payload) != id {
                return Err(VcsError::Integrity("slab blob"));
            }
            objects.insert(id, payload);
        }
        Ok(objects)
    }
}

pub fn validate_frame_bounds(frame: FrameEntry, total_bytes: u64) -> Result<Range<u64>, VcsError> {
    if frame.offset < HEADER_BYTES as u64 || frame.stored_len < TAG_BYTES as u32 {
        return Err(VcsError::Integrity("slab frame layout"));
    }
    let end = frame
        .offset
        .checked_add(u64::from(frame.stored_len))
        .ok_or(VcsError::Integrity("slab frame layout"))?;
    let min_total = end
        .checked_add(TAG_BYTES as u64 + FOOTER_BYTES as u64)
        .ok_or(VcsError::Integrity("slab frame layout"))?;
    if min_total > total_bytes {
        return Err(VcsError::Integrity("slab frame layout"));
    }
    Ok(frame.offset..end)
}

pub fn direct_frame_ranges(
    frames: &BTreeMap<u32, FrameEntry>,
    total_bytes: u64,
) -> Result<Option<Vec<Range<u64>>>, VcsError> {
    if frames.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let mut ordered = Vec::with_capacity(frames.len());
    for &frame in frames.values() {
        ordered.push(validate_frame_bounds(frame, total_bytes)?);
    }
    ordered.sort_unstable_by_key(|range| (range.start, range.end));
    let mut ranges: Vec<Range<u64>> = Vec::new();
    for range in ordered {
        if let Some(previous) = ranges.last_mut() {
            if range.start < previous.end {
                return Err(VcsError::Integrity("slab frame layout"));
            }
            if previous.end == range.start {
                previous.end = range.end;
                continue;
            }
        }
        ranges.push(range);
    }
    let selected_bytes: u64 = ranges.iter().map(|range| range.end - range.start).sum();
    let frame_bytes = total_bytes.saturating_sub(HEADER_BYTES as u64 + FOOTER_BYTES as u64);
    let dense = frames.len() > 1 && selected_bytes >= frame_bytes.div_ceil(2);
    Ok((!dense && ranges.len() <= MAX_FRAME_RANGES).then_some(ranges))
}

pub struct DirectSlabReader {
    slab_id: [u8; SLAB_ID_BYTES],
    key: SlabKey,
    total_bytes: u64,
}

impl DirectSlabReader {
    pub fn open(
        slab_id: [u8; SLAB_ID_BYTES],
        wrapped_key: &[u8],
        total_bytes: u64,
        kek: &ZoneKek,
    ) -> Result<Self, VcsError> {
        if total_bytes < HEADER_BYTES as u64 + TAG_BYTES as u64 + FOOTER_BYTES as u64 {
            return Err(VcsError::Malformed("slab length"));
        }
        let wrapped = WrappedSlabKey::decode(wrapped_key)?;
        let key = SlabKey::unwrap(
            kek,
            &wrapped,
            &wrap_aad(&slab_id, kek.zone(), kek.key_version()),
        )?;
        Ok(Self {
            slab_id,
            key,
            total_bytes,
        })
    }

    pub fn authenticate_frame(
        &self,
        index: u32,
        frame: FrameEntry,
        chunks: &[(u64, impl AsRef<[u8]>)],
    ) -> Result<AuthenticatedFrame, VcsError> {
        validate_frame_bounds(frame, self.total_bytes)?;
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
        Ok(AuthenticatedFrame {
            encoding: frame.encoding,
            stored: Arc::from(stored),
            raw_len: frame.raw_len,
        })
    }
}

fn read_range(bytes: &[u8], offset: u64, len: usize) -> Result<&[u8], VcsError> {
    let start = usize::try_from(offset).map_err(|_| VcsError::Malformed("slab range"))?;
    start
        .checked_add(len)
        .and_then(|end| bytes.get(start..end))
        .ok_or(VcsError::Malformed("slab range"))
}

pub struct SlabLayout {
    slab_id: [u8; SLAB_ID_BYTES],
    wrapped_key: [u8; WRAPPED_SLAB_KEY_BYTES],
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
            wrapped_key: header.wrapped_key.encode(),
            key,
            footer,
        })
    }

    pub fn slab_id(&self) -> [u8; SLAB_ID_BYTES] {
        self.slab_id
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
            wrapped_key: self.wrapped_key,
            key: self.key,
            frames: index.frames,
            objects: index.objects,
        })
    }
}

pub struct SlabDirectory {
    slab_id: [u8; SLAB_ID_BYTES],
    wrapped_key: [u8; WRAPPED_SLAB_KEY_BYTES],
    key: SlabKey,
    frames: Vec<FrameEntry>,
    objects: Vec<(ObjectId, SlabObjectLocation)>,
}

impl SlabDirectory {
    pub fn slab_id(&self) -> [u8; SLAB_ID_BYTES] {
        self.slab_id
    }

    pub fn wrapped_key(&self) -> [u8; WRAPPED_SLAB_KEY_BYTES] {
        self.wrapped_key
    }

    pub fn frame_table(&self) -> Vec<u8> {
        encode_frame_table(&self.frames)
    }

    pub fn objects(&self) -> &[(ObjectId, SlabObjectLocation)] {
        &self.objects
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

    pub fn frame_count(&self) -> u32 {
        self.frames.len() as u32
    }

    pub fn object_frames(&self, ids: &[ObjectId]) -> Result<Vec<u32>, VcsError> {
        let mut selected = BTreeSet::new();
        for id in ids {
            selected.insert(self.required(id)?.frame_index);
        }
        Ok(selected.into_iter().collect())
    }

    pub fn frame_range(&self, index: u32) -> Result<Range<u64>, VcsError> {
        let frame = self
            .frames
            .get(index as usize)
            .ok_or(VcsError::Malformed("slab frame index"))?;
        Ok(frame.offset..frame.offset + u64::from(frame.stored_len))
    }

    pub fn ranges_for_frames(
        &self,
        selected: &BTreeSet<u32>,
    ) -> Result<Option<Vec<Range<u64>>>, VcsError> {
        let selected_count = selected.len();
        if selected_count == 0 {
            return Ok(Some(Vec::new()));
        }
        if selected_count > 1 && selected_count == self.frames.len() {
            return Ok(None);
        }
        let mut ranges: Vec<Range<u64>> = Vec::new();
        for &index in selected {
            let range = self.frame_range(index)?;
            if let Some(previous) = ranges.last_mut()
                && previous.end == range.start
            {
                previous.end = range.end;
            } else {
                ranges.push(range);
            }
        }
        let selected_bytes: u64 = ranges.iter().map(|range| range.end - range.start).sum();
        let frame_bytes = self.frames.last().map_or(0, |last| {
            last.offset + u64::from(last.stored_len) - SlabLayout::HEADER_LEN
        });
        let dense = selected_count > 1 && selected_bytes >= frame_bytes.div_ceil(2);
        Ok((!dense && ranges.len() <= MAX_FRAME_RANGES).then_some(ranges))
    }

    pub fn frame_ranges(&self, ids: &[ObjectId]) -> Result<Option<Vec<Range<u64>>>, VcsError> {
        let selected: BTreeSet<u32> = self.object_frames(ids)?.into_iter().collect();
        self.ranges_for_frames(&selected)
    }

    pub fn authenticate_frame(
        &self,
        index: u32,
        chunks: &[(u64, impl AsRef<[u8]>)],
    ) -> Result<AuthenticatedFrame, VcsError> {
        let frame = *self
            .frames
            .get(index as usize)
            .ok_or(VcsError::Malformed("slab frame index"))?;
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
        Ok(AuthenticatedFrame {
            encoding: frame.encoding,
            stored: Arc::from(stored),
            raw_len: frame.raw_len,
        })
    }

    fn read_frame(
        &self,
        index: u32,
        chunks: &[(u64, impl AsRef<[u8]>)],
    ) -> Result<Vec<u8>, VcsError> {
        self.authenticate_frame(index, chunks)?.decode()
    }

    pub fn read_objects_from_frames(
        &self,
        ids: &[ObjectId],
        frames: &BTreeMap<u32, AuthenticatedFrame>,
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
            let frame = frames
                .get(&index)
                .ok_or(VcsError::Malformed("slab range"))?;
            let raw = frame.decode()?;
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

    pub fn authenticate_all_frames(&self) -> Result<Vec<(u32, AuthenticatedFrame)>, VcsError> {
        let chunks = [(0_u64, self.bytes)];
        (0..self.directory.frame_count())
            .map(|index| Ok((index, self.directory.authenticate_frame(index, &chunks)?)))
            .collect()
    }

    pub fn directory(&self) -> &SlabDirectory {
        &self.directory
    }

    pub fn into_directory(self) -> SlabDirectory {
        self.directory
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
