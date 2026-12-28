mod authorize;
mod codec;
mod compression;
mod delta;
mod error;
mod frames;
mod id;
mod inline;
mod keys;
mod line_merge;
mod line_room;
mod line_search;
mod manifest;
mod manifest_chunks;
mod merge;
mod oid;
mod open_pages;
mod policy;
mod repetitive_diff;
mod settled_diff;
mod slab;
mod slab_format;
mod slab_reader;
mod unified_diff;
mod union;
mod upload;
mod wire;

pub use authorize::{
    MAX_FILE_PATH_BYTES, PathRejection, PathRejectionReason, WriteTarget, authorize_op,
    authorize_path,
};
pub use delta::{
    DeltaOp, MARKER_FILE, ZoneDelta, folders_beyond, is_canonical_file_path,
    is_reserved_workspace_path,
};
pub use error::VcsError;
pub use frames::{
    OBJECT_FRAMES_CONTENT_TYPE, OBJECT_FRAMES_MAGIC, OBJECT_FRAMES_VERSION,
    OBJECT_FRAMES_VERSION_HEADER, OBJECT_FRAMES_VERSION_V2, ObjectFrameEncoder,
    decode_object_frames, encode_object_frames, object_frames_header,
};
pub use id::{ChangeId, FileMode, HashDomain, ObjectId, blob_id};
pub use inline::{Incarnation, inline_key_version, open_inline_object, seal_inline_object};
pub use keys::{MasterKey, MasterKeyRing, ZoneKek, derive_zone_kek, slab_storage_key};
pub use line_merge::line_changes;
pub use line_search::MergeWork;
pub use manifest::{ZoneEntry, ZoneManifest};
pub use manifest_chunks::{
    ManifestChunk, ManifestChunking, chunked_manifest_root, concat_chunks, group_ops_by_chunk,
    manifest_id, owning_chunk, remove_paths,
};
pub use merge::{
    MainHistory, MergeConflict, MergeConflictKind, VersionSide, ZoneMergeOutcome, merge_zone_deltas,
};
pub use oid::{native_empty_main_oid, native_main_oid, native_revision_oid};
pub use open_pages::{DEFAULT_OPEN_PAGE_ENTRIES, OpenPage, OpenPages};
pub use policy::policy_digest;
pub use slab::{SealedSlab, SlabWriter};
pub use slab_format::slab_key_version;
pub use slab_reader::{SlabDirectory, SlabLayout, SlabReader};
pub use unified_diff::{TextMetrics, UNIFIED_DIFF_CONTEXT_LINES, text_metrics, unified_diff};
pub use union::{UnionEntry, union_view_manifests};
pub use upload::{
    UPLOAD_CONTENT_TYPE, UPLOAD_MAGIC, UPLOAD_VERSION, UploadRequest, decode_upload, encode_upload,
};
pub use wire::{
    ApplyRequest, ApplyResponse, CommittedZone, INLINE_UPLOAD_LIMIT_BYTES, MAIN_REF,
    ManifestChunkPage, NATIVE_PROTOCOL_VERSION, NativeRequestRevisionRequest,
    NativeRequestRevisionResponse, ObjectsRequest, OpenRequest, OpenResponse, PrepareRequest,
    PrepareResponse, PublishedSlabDescriptor, SyncCheckout, SyncRequest, SyncResponse,
    UploadedObject, WireObject, ZoneFrontierSummary,
};
