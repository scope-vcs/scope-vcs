use super::{Blobs, SlabIo, blocking, cache_metrics, log_slab_read, verify_length};
use crate::{
    error::ApiError,
    state::AppState,
    vcs::{
        slab_reads::cache::{DirectoryKey, SlabReadMode},
        storage::{SlabRef, WantedSlabObject, reader_kek},
    },
};
use scope_vcs::{
    DirectSlabReader, FrameEntry, Incarnation, ObjectId, SLAB_ID_BYTES, SlabObjectLocation,
    WRAPPED_SLAB_KEY_BYTES, validate_frame_bounds,
};
use std::{ops::Range, time::Instant};

pub(super) struct DirectTarget {
    slab_id: [u8; SLAB_ID_BYTES],
    key_version: u32,
    wrapped_key: [u8; WRAPPED_SLAB_KEY_BYTES],
    frame_index: u32,
    frame: FrameEntry,
    frame_range: Range<u64>,
    object_id: ObjectId,
    location: SlabObjectLocation,
}

impl DirectTarget {
    pub(super) fn build(
        slab: &SlabRef,
        wanted: &[WantedSlabObject],
        read_mode: SlabReadMode,
    ) -> Option<Self> {
        if read_mode != SlabReadMode::WebFile {
            return None;
        }
        let [item] = wanted else {
            return None;
        };
        let hint = item.direct.as_ref()?;
        let Ok(slab_id_vec) = hex::decode(&slab.slab_id) else {
            tracing::warn!(slab_id = %slab.slab_id, "ignoring direct hints for malformed slab id");
            return None;
        };
        let Ok(slab_id) = <[u8; SLAB_ID_BYTES]>::try_from(slab_id_vec.as_slice()) else {
            tracing::warn!(slab_id = %slab.slab_id, "ignoring direct hints for invalid slab id length");
            return None;
        };
        let Ok(frame_range) = validate_frame_bounds(hint.frame, slab.compressed_bytes) else {
            tracing::warn!(
                slab_id = %slab.slab_id,
                frame_index = hint.frame_index,
                "out-of-bounds DB slab frame metadata; falling back to slab directory"
            );
            return None;
        };
        let Ok(length) = u32::try_from(item.size_bytes) else {
            tracing::warn!(
                slab_id = %slab.slab_id,
                object_id = %item.object_id,
                "oversized object for direct slab read; falling back to slab directory"
            );
            return None;
        };
        let end = u64::from(hint.offset_in_frame) + u64::from(length);
        if end > u64::from(hint.frame.raw_len) {
            tracing::warn!(
                slab_id = %slab.slab_id,
                object_id = %item.object_id,
                frame_index = hint.frame_index,
                "out-of-bounds DB slab object location; falling back to slab directory"
            );
            return None;
        }
        Some(Self {
            slab_id,
            key_version: hint.key_version,
            wrapped_key: hint.wrapped_key,
            frame_index: hint.frame_index,
            frame: hint.frame,
            frame_range,
            object_id: item.object_id,
            location: SlabObjectLocation {
                frame_index: hint.frame_index,
                offset_in_frame: hint.offset_in_frame,
                length,
            },
        })
    }
}

pub(super) enum DirectCacheOutcome {
    Hit(Result<Blobs, ApiError>),
    Miss,
    Fallback,
}

pub(super) enum DirectReadOutcome {
    Done(Blobs),
    Unsupported,
    Fallback,
}

pub(super) async fn try_cached(
    state: &AppState,
    slab: &SlabRef,
    dir_key: &DirectoryKey,
    target: &DirectTarget,
    start: Instant,
) -> DirectCacheOutcome {
    let Some(cached) = state
        .slab_reads
        .get_frames(dir_key, &[target.frame_index])
        .remove(&target.frame_index)
    else {
        return DirectCacheOutcome::Miss;
    };
    if let Err(error) = verify_length(slab.compressed_bytes, cached.total_bytes) {
        let result = Err(error);
        log_slab_read(
            &cache_metrics(false, 0, 1, cached.total_bytes, start.elapsed()),
            &result,
        );
        return DirectCacheOutcome::Hit(result);
    }
    let object_id = target.object_id;
    let location = target.location;
    match blocking(move || cached.frame.read_objects(&[(object_id, location)])).await {
        Ok(blobs) => {
            let result = Ok(blobs);
            log_slab_read(
                &cache_metrics(false, 1, 1, slab.compressed_bytes, start.elapsed()),
                &result,
            );
            DirectCacheOutcome::Hit(result)
        }
        Err(error) => {
            tracing::warn!(
                slab_id = %slab.slab_id,
                ?error,
                "direct slab frame cache hit failed verification; falling back to slab directory"
            );
            DirectCacheOutcome::Fallback
        }
    }
}

pub(super) async fn read_direct(
    io: &mut SlabIo<'_>,
    state: &AppState,
    repo: Incarnation<'_>,
    dir_key: &DirectoryKey,
    target: DirectTarget,
) -> Result<DirectReadOutcome, ApiError> {
    let DirectTarget {
        slab_id,
        key_version,
        wrapped_key,
        frame_index,
        frame,
        frame_range,
        object_id,
        location,
    } = target;
    if let Some(cached) = state
        .slab_reads
        .get_frames(dir_key, &[frame_index])
        .remove(&frame_index)
    {
        verify_length(io.total, cached.total_bytes)?;
        io.frame_hits = 1;
        match blocking(move || cached.frame.read_objects(&[(object_id, location)])).await {
            Ok(blobs) => {
                io.mode = "cache";
                return Ok(DirectReadOutcome::Done(blobs));
            }
            Err(error) => {
                tracing::warn!(
                    slab_id = %io.slab.slab_id,
                    ?error,
                    "direct slab frame cache hit failed verification; falling back to slab directory"
                );
                io.frame_hits = 0;
                return Ok(DirectReadOutcome::Fallback);
            }
        }
    }

    let kek = match reader_kek(&state.vcs_master_keys, repo, &io.slab.zone, key_version) {
        Ok(kek) => kek,
        Err(error) => {
            tracing::warn!(
                slab_id = %io.slab.slab_id,
                key_version,
                ?error,
                "direct slab key lookup failed; falling back to slab directory"
            );
            return Ok(DirectReadOutcome::Fallback);
        }
    };
    let range_start = frame_range.start;
    let Some(chunk) = io.optional_range(frame_range).await? else {
        return Ok(DirectReadOutcome::Unsupported);
    };
    let total = io.total;
    match blocking(move || {
        let reader = DirectSlabReader::open(slab_id, &wrapped_key, total, &kek)?;
        let authenticated =
            reader.authenticate_frame(frame_index, frame, &[(range_start, chunk)])?;
        let blobs = authenticated.read_objects(&[(object_id, location)])?;
        Ok((authenticated, blobs))
    })
    .await
    {
        Ok((authenticated, blobs)) => {
            state
                .slab_reads
                .insert_frames(dir_key, io.total, [(frame_index, authenticated)]);
            io.mode = "direct_range";
            Ok(DirectReadOutcome::Done(blobs))
        }
        Err(error) => {
            tracing::warn!(
                slab_id = %io.slab.slab_id,
                ?error,
                "direct slab read failed verification; falling back to slab directory"
            );
            Ok(DirectReadOutcome::Fallback)
        }
    }
}
