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
mod manifest;
mod merge;
mod policy;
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
pub use frames::{
    OBJECT_FRAMES_MAGIC, OBJECT_FRAMES_VERSION, decode_object_frames, encode_object_frames,
};
pub use id::{ChangeId, FileMode, HashDomain, ObjectId, blob_id};
pub use inline::{Incarnation, open_inline_object, seal_inline_object};
pub use keys::{MasterKey, ZoneKek, derive_zone_kek, slab_storage_key};
pub use manifest::{ZoneEntry, ZoneManifest};
pub use merge::{
    MainHistory, MergeConflict, MergeConflictKind, VersionSide, ZoneMergeOutcome, merge_zone_deltas,
};
pub use policy::policy_digest;
pub use slab::{SealedSlab, SlabWriter};
pub use slab_reader::SlabReader;
pub use union::{UnionEntry, union_view_manifests};
pub use wire::{
    ApplyRequest, ApplyResponse, CommittedZone, INLINE_UPLOAD_LIMIT_BYTES, MAIN_REF, MergeRequest,
    MergeResponse, NATIVE_PROTOCOL_VERSION, ObjectsRequest, OpenRequest, OpenResponse,
    PrepareRequest, PrepareResponse, PublishedSlabDescriptor, SyncRequest, SyncResponse,
    UploadedObject, WireObject, ZoneFrontierSummary,
};
