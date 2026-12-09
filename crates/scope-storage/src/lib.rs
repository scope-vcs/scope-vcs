mod backend;
pub mod config;
mod envelope;
mod error;
mod file;
mod memory;
mod objects;
mod presign;
mod s3;

pub use backend::{MultipartUpload, ObjectBackend, RemoteReader, UploadedPart};
pub use envelope::{ENCODING_VERSION, EncryptionKey};
pub use error::{BackendError, BackendErrorKind, EnvelopeError};
pub use file::FileBackend;
pub use memory::MemoryBackend;
pub use objects::{
    EncryptedObjectStore, OBJECT_FRAME_BYTES, ObjectFrames, ObjectStore, ObjectStoreError,
    ObjectStoreErrorKind, content_object_for_bytes, delete_source_blobs, ensure_object_size,
    object_key, object_too_large, put_source_blob, read_bounded, source_blob_bytes,
    write_source_blob_to,
};
pub use presign::{PresignedRequest, S3Presigner};
pub use s3::{S3Backend, S3Settings};
