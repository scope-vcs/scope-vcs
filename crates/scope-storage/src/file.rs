use crate::{BackendError, ObjectBackend, ObjectRange, RemoteReader, backend::range_len};
use async_trait::async_trait;
use bytes::Bytes;
use std::{
    ops::Range,
    path::{Path, PathBuf},
};
use tokio::{
    fs::{self, File, OpenOptions},
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
};

#[derive(Clone, Debug)]
pub struct FileBackend {
    root: PathBuf,
}

impl FileBackend {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, BackendError> {
        let root = root.into();
        if root.as_os_str().is_empty() {
            return Err(BackendError::new("filesystem object root is required"));
        }
        Ok(Self { root })
    }

    fn uploads_root(&self) -> PathBuf {
        self.root.join("multipart")
    }

    fn object_path(&self, key: &str) -> Result<PathBuf, BackendError> {
        validate_key(key)?;
        Ok(self.root.join("objects").join(key))
    }
}

#[async_trait]
impl ObjectBackend for FileBackend {
    async fn put(&self, key: &str, bytes: Bytes) -> Result<(), BackendError> {
        let final_path = self.object_path(key)?;
        let parent = final_path
            .parent()
            .ok_or_else(|| BackendError::new("filesystem object path has no parent"))?
            .to_path_buf();
        fs::create_dir_all(&parent).await?;
        fs::create_dir_all(self.uploads_root()).await?;
        let temp_path = self
            .uploads_root()
            .join(format!("{}.put", random_upload_id()?));
        let result = async {
            let mut file = create_new(&temp_path).await?;
            file.write_all(&bytes).await?;
            commit_temp(file, &temp_path, &final_path, parent).await
        }
        .await;
        if result.is_err() {
            fs::remove_file(&temp_path).await.ok();
        }
        result
    }

    async fn read(&self, key: &str) -> Result<RemoteReader, BackendError> {
        let path = self.object_path(key)?;
        let file = File::open(path).await?;
        Ok(Box::pin(file))
    }

    async fn read_range(
        &self,
        key: &str,
        range: Range<u64>,
    ) -> Result<Option<ObjectRange>, BackendError> {
        let len = range_len(&range)?;
        let mut file = File::open(self.object_path(key)?).await?;
        let total_bytes = file.metadata().await?.len();
        if range.end > total_bytes {
            return Err(BackendError::new("range exceeds object length"));
        }
        file.seek(std::io::SeekFrom::Start(range.start)).await?;
        let mut bytes = vec![0; len];
        file.read_exact(&mut bytes).await?;
        Ok(Some(ObjectRange {
            bytes: bytes.into(),
            total_bytes,
        }))
    }

    async fn delete(&self, key: &str) -> Result<(), BackendError> {
        let path = self.object_path(key)?;
        match fs::remove_file(path).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(BackendError::from(error)),
        }
    }

    async fn readiness_check(&self) -> Result<(), BackendError> {
        fs::create_dir_all(self.root.join("objects")).await?;
        Ok(())
    }
}

fn validate_key(key: &str) -> Result<(), BackendError> {
    if key.split('/').any(|component| {
        component.is_empty()
            || component == "."
            || component == ".."
            || !component
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    }) {
        return Err(BackendError::new("filesystem object key is invalid"));
    }
    Ok(())
}

fn random_upload_id() -> Result<String, BackendError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|error| BackendError::new(format!("creating object upload id: {error}")))?;
    Ok(hex::encode(bytes))
}

async fn create_new(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .await
}

async fn commit_temp(
    file: File,
    temp_path: &Path,
    final_path: &Path,
    directory: PathBuf,
) -> Result<(), BackendError> {
    file.sync_all().await?;
    drop(file);
    fs::rename(temp_path, final_path).await?;
    sync_directory(directory).await.map_err(BackendError::from)
}

async fn sync_directory(directory: PathBuf) -> std::io::Result<()> {
    tokio::task::spawn_blocking(move || std::fs::File::open(directory)?.sync_all())
        .await
        .map_err(std::io::Error::other)?
}
