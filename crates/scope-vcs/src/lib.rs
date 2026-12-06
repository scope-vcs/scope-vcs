mod authorize;
mod codec;
mod compression;
mod delta;
mod error;
mod id;
mod keys;
mod line_merge;
mod manifest;
mod merge;
mod slab;
mod slab_format;
mod slab_reader;
mod union;
mod wire;

pub use authorize::{PathRejection, PathRejectionReason, authorize_op, authorize_path};
pub use delta::{
    DeltaOp, MARKER_FILE, ZoneDelta, is_canonical_file_path, is_reserved_workspace_path,
};
pub use error::VcsError;
pub use id::{ChangeId, FileMode, HashDomain, ObjectId, blob_id};
pub use keys::{MasterKey, ZoneKek, derive_zone_kek, slab_storage_key};
pub use manifest::{ZoneEntry, ZoneManifest};
pub use merge::{
    ConflictEntry, ConflictKind, MainHistory, MergedBlob, VersionSide, ZoneMergeOutcome,
    merge_zone_deltas,
};
pub use slab::{SealedSlab, SlabWriter};
pub use slab_reader::SlabReader;
pub use union::{UnionEntry, union_view_manifests};
pub use wire::{
    ApplyRequest, ApplyResponse, INLINE_UPLOAD_LIMIT_BYTES, MAIN_REF, MergeRequest, MergeResponse,
    OpenRequest, OpenResponse, PrepareRequest, PrepareResponse, PublishedSlabDescriptor,
    SlabObjectsResponse, SyncRequest, SyncResponse, UploadedObject, WireObject,
    ZoneFrontierSummary,
};
