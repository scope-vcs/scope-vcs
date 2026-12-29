use crate::{
    backend::{MultipartUpload, ObjectBackend, ObjectRange, RemoteReader, UploadedPart, range_len},
    error::BackendError,
};
use async_trait::async_trait;
use aws_sdk_s3::{
    Client,
    config::{
        BehaviorVersion, Credentials, Region, SharedCredentialsProvider, retry::RetryConfig,
        timeout::TimeoutConfig,
    },
    error::SdkError,
    operation::get_object::{GetObjectError, GetObjectOutput},
    primitives::ByteStream,
    types::{CompletedMultipartUpload, CompletedPart},
};
use bytes::Bytes;
use std::{error::Error, future::Future, ops::Range, sync::Arc, time::Duration};
use tokio::io::AsyncReadExt as _;

const REMOTE_READ_ATTEMPTS: usize = 3;
pub(crate) const READ_SILENCE_LIMIT: Duration = Duration::from_secs(5);

type GetObjectSdkError = SdkError<GetObjectError>;

#[derive(Clone)]
pub struct S3Settings {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    pub force_path_style: bool,
    pub read_silence_limit: Duration,
}

#[derive(Clone)]
pub struct S3Backend {
    client: Client,
    bucket: Arc<str>,
    read_silence_limit: Duration,
}

impl S3Backend {
    async fn get(&self, key: &str, range: Option<String>) -> Result<GetObjectOutput, BackendError> {
        retry_remote_read(
            || {
                self.client
                    .get_object()
                    .bucket(self.bucket.as_ref())
                    .key(key)
                    .set_range(range.clone())
                    .customize()
                    .config_override(
                        aws_sdk_s3::config::Builder::new()
                            .retry_config(RetryConfig::standard().with_max_attempts(1))
                            .timeout_config(
                                TimeoutConfig::builder()
                                    .read_timeout(self.read_silence_limit)
                                    .build(),
                            ),
                    )
                    .send()
            },
            is_retryable_get_error,
            tokio::time::sleep,
        )
        .await
        .map_err(|error| {
            if is_missing_object(&error) {
                BackendError::not_found(format!("object {key} not found"))
            } else {
                s3_request_error("get object", key, error)
            }
        })
    }

    async fn abort_upload(
        &self,
        key: &str,
        upload_id: impl Into<String>,
    ) -> Result<(), BackendError> {
        self.client
            .abort_multipart_upload()
            .bucket(self.bucket.as_ref())
            .key(key)
            .upload_id(upload_id)
            .send()
            .await
            .map_err(|error| s3_request_error("abort multipart upload", key, error))?;
        Ok(())
    }

    pub fn new(settings: S3Settings) -> Result<Self, BackendError> {
        if settings.endpoint.trim().is_empty()
            || settings.bucket.trim().is_empty()
            || settings.region.trim().is_empty()
            || settings.access_key_id.trim().is_empty()
            || settings.secret_access_key.is_empty()
        {
            return Err(BackendError::new(
                "S3 endpoint, bucket, region, and credentials are required",
            ));
        }
        let credentials = Credentials::new(
            settings.access_key_id,
            settings.secret_access_key,
            None,
            None,
            "scope-storage",
        );
        let config = aws_sdk_s3::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .endpoint_url(settings.endpoint.trim_end_matches('/'))
            .region(Region::new(settings.region))
            .credentials_provider(SharedCredentialsProvider::new(credentials))
            .force_path_style(settings.force_path_style)
            .build();
        Ok(Self {
            client: Client::from_conf(config),
            bucket: Arc::from(settings.bucket),
            read_silence_limit: settings.read_silence_limit,
        })
    }
}

fn s3_request_error(
    operation: &str,
    key: &str,
    error: impl Error + Send + Sync + 'static,
) -> BackendError {
    BackendError::with_source(format!("S3 {operation} failed for object {key}"), error)
}

fn is_retryable_get_error(error: &GetObjectSdkError) -> bool {
    match error {
        SdkError::TimeoutError(_) | SdkError::DispatchFailure(_) | SdkError::ResponseError(_) => {
            true
        }
        SdkError::ServiceError(error) => {
            matches!(error.raw().status().as_u16(), 429 | 500 | 502 | 503 | 504)
                || aws_sdk_s3::error::ProvideErrorMetadata::code(error.err())
                    == Some("RequestCanceled")
        }
        SdkError::ConstructionFailure(_) | _ => false,
    }
}

async fn retry_remote_read<T, E, Operation, OperationFuture, Retryable, Sleep, SleepFuture>(
    mut operation: Operation,
    retryable: Retryable,
    mut sleep: Sleep,
) -> Result<T, E>
where
    Operation: FnMut() -> OperationFuture,
    OperationFuture: Future<Output = Result<T, E>>,
    Retryable: Fn(&E) -> bool,
    Sleep: FnMut(Duration) -> SleepFuture,
    SleepFuture: Future<Output = ()>,
{
    let mut attempt = 1;
    loop {
        match operation().await {
            Ok(value) => return Ok(value),
            Err(error) if attempt < REMOTE_READ_ATTEMPTS && retryable(&error) => {
                tracing::debug!(attempt, "retrying S3 object read");
                sleep(remote_read_delay(attempt)).await;
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

fn remote_read_delay(failed_attempt: usize) -> Duration {
    let base_millis = 25_u64 << failed_attempt.saturating_sub(1);
    let mut random = [0_u8; 1];
    let jitter = if getrandom::fill(&mut random).is_ok() {
        u64::from(random[0]) * base_millis / 510
    } else {
        0
    };
    Duration::from_millis(base_millis + jitter)
}

#[async_trait]
impl ObjectBackend for S3Backend {
    fn minimum_part_bytes(&self) -> usize {
        5 * 1024 * 1024
    }

    async fn put(&self, key: &str, bytes: Bytes) -> Result<(), BackendError> {
        self.client
            .put_object()
            .bucket(self.bucket.as_ref())
            .key(key)
            .body(ByteStream::from(bytes))
            .send()
            .await
            .map_err(|error| s3_request_error("put object", key, error))?;
        Ok(())
    }

    async fn begin(&self, key: &str) -> Result<MultipartUpload, BackendError> {
        let response = self
            .client
            .create_multipart_upload()
            .bucket(self.bucket.as_ref())
            .key(key)
            .send()
            .await
            .map_err(|error| s3_request_error("create multipart upload", key, error))?;
        let upload_id = response
            .upload_id()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| BackendError::new("S3 did not return a multipart upload id"))?;
        Ok(MultipartUpload {
            key: key.to_string(),
            upload_id: upload_id.to_string(),
        })
    }

    async fn upload_part(
        &self,
        upload: &MultipartUpload,
        part_number: i32,
        bytes: Bytes,
    ) -> Result<UploadedPart, BackendError> {
        let response = self
            .client
            .upload_part()
            .bucket(self.bucket.as_ref())
            .key(&upload.key)
            .upload_id(&upload.upload_id)
            .part_number(part_number)
            .body(ByteStream::from(bytes))
            .send()
            .await
            .map_err(|error| s3_request_error("upload part", &upload.key, error))?;
        let etag = response
            .e_tag()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| BackendError::new("S3 did not return an ETag for a multipart part"))?;
        Ok(UploadedPart {
            part_number,
            etag: etag.to_string(),
        })
    }

    async fn complete(
        &self,
        upload: MultipartUpload,
        parts: Vec<UploadedPart>,
    ) -> Result<(), BackendError> {
        let parts = parts
            .into_iter()
            .map(|part| {
                CompletedPart::builder()
                    .part_number(part.part_number)
                    .e_tag(part.etag)
                    .build()
            })
            .collect::<Vec<_>>();
        let completed = CompletedMultipartUpload::builder()
            .set_parts(Some(parts))
            .build();
        self.client
            .complete_multipart_upload()
            .bucket(self.bucket.as_ref())
            .key(&upload.key)
            .upload_id(upload.upload_id)
            .multipart_upload(completed)
            .send()
            .await
            .map_err(|error| s3_request_error("complete multipart upload", &upload.key, error))?;
        Ok(())
    }

    async fn abort(&self, upload: MultipartUpload) -> Result<(), BackendError> {
        self.abort_upload(&upload.key, upload.upload_id).await
    }

    async fn abort_incomplete(&self, key: &str) -> Result<(), BackendError> {
        let mut key_marker = None;
        let mut upload_id_marker = None;
        loop {
            let response = self
                .client
                .list_multipart_uploads()
                .bucket(self.bucket.as_ref())
                .prefix(key)
                .set_key_marker(key_marker.clone())
                .set_upload_id_marker(upload_id_marker.clone())
                .send()
                .await
                .map_err(|error| s3_request_error("list multipart uploads", key, error))?;
            for upload in response.uploads() {
                let Some(upload_key) = upload.key() else {
                    continue;
                };
                let Some(upload_id) = upload.upload_id() else {
                    continue;
                };
                if upload_key == key {
                    self.abort_upload(upload_key, upload_id).await?;
                }
            }
            if response.is_truncated() != Some(true) {
                return Ok(());
            }
            key_marker = response.next_key_marker().map(ToOwned::to_owned);
            upload_id_marker = response.next_upload_id_marker().map(ToOwned::to_owned);
            if key_marker.is_none() {
                return Err(BackendError::new(
                    "S3 multipart listing was truncated without a next key marker",
                ));
            }
        }
    }

    async fn read(&self, key: &str) -> Result<RemoteReader, BackendError> {
        let response = self.get(key, None).await?;
        Ok(Box::pin(response.body.into_async_read()))
    }

    async fn read_range(
        &self,
        key: &str,
        range: Range<u64>,
    ) -> Result<Option<ObjectRange>, BackendError> {
        let len = range_len(&range)?;
        let bounds = format!("{}-{}", range.start, range.end - 1);
        let response = self.get(key, Some(format!("bytes={bounds}"))).await?;
        range_response(response, &bounds, range.end, len).await
    }

    async fn delete(&self, key: &str) -> Result<(), BackendError> {
        self.client
            .delete_object()
            .bucket(self.bucket.as_ref())
            .key(key)
            .send()
            .await
            .map_err(|error| s3_request_error("delete object", key, error))?;
        Ok(())
    }

    async fn readiness_check(&self) -> Result<(), BackendError> {
        self.client
            .head_bucket()
            .bucket(self.bucket.as_ref())
            .send()
            .await
            .map_err(|error| s3_request_error("head bucket", &self.bucket, error))?;
        Ok(())
    }
}

async fn range_response(
    response: GetObjectOutput,
    bounds: &str,
    end: u64,
    len: usize,
) -> Result<Option<ObjectRange>, BackendError> {
    let Some(content_range) = response.content_range() else {
        if response
            .content_length()
            .is_some_and(|size| size <= len as i64)
        {
            return Err(BackendError::new("S3 range response omitted Content-Range"));
        }
        return Ok(None);
    };
    let total_bytes = content_range
        .strip_prefix(&format!("bytes {bounds}/"))
        .and_then(|size| size.parse::<u64>().ok())
        .filter(|size| *size >= end)
        .ok_or_else(|| BackendError::new("S3 returned an invalid content range"))?;
    if response
        .content_length()
        .is_some_and(|size| size != len as i64)
    {
        return Err(BackendError::new("S3 returned an invalid range length"));
    }
    let mut bytes = Vec::with_capacity(len);
    response
        .body
        .into_async_read()
        .take(len as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() != len {
        return Err(BackendError::new(
            "S3 returned an incomplete or oversized range",
        ));
    }
    Ok(Some(ObjectRange {
        bytes: bytes.into(),
        total_bytes,
    }))
}

fn is_missing_object(error: &GetObjectSdkError) -> bool {
    let SdkError::ServiceError(error) = error else {
        return false;
    };
    aws_sdk_s3::error::ProvideErrorMetadata::code(error.err()) == Some("NoSuchKey")
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_sdk_s3::{config::http::HttpResponse, error::ErrorMetadata, primitives::SdkBody};
    use std::io;

    #[tokio::test]
    async fn range_response_rejects_shifted_and_truncated_data() {
        let response = |range: &str, bytes: &'static [u8]| {
            GetObjectOutput::builder()
                .content_range(range)
                .body(ByteStream::from_static(bytes))
                .build()
        };
        let read = |response| range_response(response, "2-4", 5, 3);
        let exact = read(response("bytes 2-4/9", b"abc"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(exact.total_bytes, 9);
        assert_eq!(exact.bytes, b"abc"[..]);
        assert!(read(response("bytes 3-5/9", b"abc")).await.is_err());
        assert!(read(response("bytes 2-4/9", b"ab")).await.is_err());
        assert!(read(response("bytes 2-4/9", b"abcd")).await.is_err());
        let ignored = GetObjectOutput::builder().content_length(9).build();
        assert!(read(ignored).await.unwrap().is_none());
    }

    fn service_error(code: &str, status: u16) -> GetObjectSdkError {
        let error = GetObjectError::generic(ErrorMetadata::builder().code(code).build());
        let response = HttpResponse::new(status.try_into().unwrap(), SdkBody::empty());
        SdkError::service_error(error, response)
    }

    #[test]
    fn only_no_such_key_means_the_object_is_missing() {
        assert!(is_missing_object(&service_error("NoSuchKey", 404)));
        assert!(!is_missing_object(&service_error("NoSuchBucket", 404)));
        assert!(!is_missing_object(&service_error("", 404)));
        assert!(!is_missing_object(&service_error("AccessDenied", 403)));
    }

    #[test]
    fn get_object_retries_only_temporary_failures() {
        let timeout = GetObjectSdkError::timeout_error(io::Error::new(
            io::ErrorKind::TimedOut,
            "request timed out",
        ));
        let construction = GetObjectSdkError::construction_failure(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid request",
        ));

        assert!(is_retryable_get_error(&timeout));
        assert!(!is_retryable_get_error(&construction));
        for (code, status, retryable) in [
            ("ServiceUnavailable", 503, true),
            ("SlowDown", 429, true),
            ("InternalError", 500, true),
            ("RequestCanceled", 400, true),
            ("AccessDenied", 403, false),
            ("NoSuchKey", 404, false),
        ] {
            assert_eq!(
                is_retryable_get_error(&service_error(code, status)),
                retryable,
                "{code}"
            );
        }
    }
}
