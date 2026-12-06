pub mod chunking;
mod codec;
mod compression;
pub mod delta;
pub mod error;
pub mod id;
pub mod keys;
mod line_merge;
pub mod manifest;
pub mod manifest_store;
pub mod merge;
pub mod promotion;
pub mod request_guard;
pub mod slab;
mod slab_format;
pub mod slab_reader;
pub mod union;
pub mod wire;

pub use chunking::{
    BlobLayout, CHUNK_AVG_BYTES, CHUNK_MAX_BYTES, CHUNK_MIN_BYTES, CHUNK_THRESHOLD_BYTES,
    ChunkManifest, ChunkRef, PreparedBlob, prepare_blob,
};
pub use delta::{DeltaOp, ZoneDelta, is_canonical_file_path};
pub use error::VcsError;
pub use id::{ChangeId, FileMode, HashDomain, ObjectId};
pub use keys::{MasterKey, ZoneKek, derive_zone_kek, slab_storage_key};
pub use manifest::{ManifestChange, ZoneEntry, ZoneManifest};
pub use manifest_store::{
    DEFAULT_SHARD_COUNT, ManifestLayout, ManifestShard, SHARD_THRESHOLD_ENTRIES, ShardPolicy,
    ShardedManifestRoot, StoredManifest,
};
pub use merge::{
    ConflictEntry, ConflictKind, MainHistory, ManifestHistory, MergedBlob, VersionSide,
    ZoneMergeOutcome, merge_zone_deltas,
};
pub use promotion::{TransferContext, ZoneSide, ZoneTransfer, promote_paths, redact_paths};
pub use request_guard::{RequestPathRejection, RequestRejectionReason, RequestScope};
pub use slab::{SealedSlab, SlabWriter, TARGET_FRAME_BYTES, TARGET_SLAB_BYTES};
pub use slab_format::{
    SLAB_FOOTER_MAGIC, SLAB_FORMAT_VERSION, SLAB_ID_BYTES, SLAB_MAGIC, SlabObjectKind,
    SlabObjectLocation,
};
pub use slab_reader::{SlabReader, SlabSource};
pub use union::{UnionEntry, union_view_manifests};
pub use wire::{
    ApplyMode, ApplyRequest, ApplyResponse, CandidateObject, INLINE_UPLOAD_LIMIT_BYTES, MAIN_REF,
    MergeRequest, MergeResponse, OpenRequest, OpenResponse, PrepareRequest, PrepareResponse,
    ProposedPathOp, PublishedSlabDescriptor, SlabObjectsResponse, SyncRequest, SyncResponse,
    UploadedObject, WireObject, ZoneFrontierSummary,
};
