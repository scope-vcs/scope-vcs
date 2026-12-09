mod backend;
pub mod config;
mod envelope;
mod error;
mod file;
mod memory;
mod objects;
mod s3;

pub use backend::{MultipartUpload, ObjectBackend, RemoteReader, UploadedPart};
pub use envelope::{ENCODING_VERSION, EncryptionKey};
pub use error::{BackendError, BackendErrorKind, EnvelopeError};
pub use file::FileBackend;
pub use memory::MemoryBackend;
pub use objects::{
    EncryptedObjectStore, OBJECT_FRAME_BYTES, ObjectFrames, ObjectStore, ObjectStoreError,
    ObjectStoreErrorKind, ensure_object_size, object_too_large, read_bounded,
};
pub use s3::{S3Backend, S3Settings};
