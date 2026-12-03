use scope_domain::requests::attachments::RequestAttachmentLimits;
use scope_postgres::db::MetadataPoolConfig;
use scope_service_runtime::env;
use std::{path::PathBuf, time::Duration};

pub(crate) const DEFAULT_HEALTH_PORT: u16 = 8080;

#[derive(Clone, Debug)]
pub(crate) struct CodecLimits {
    pub max_source_bytes: u64,
    pub max_image_source_bytes: u64,
    pub max_video_source_bytes: u64,
    pub max_image_pixels: u64,
    pub max_video_pixels: u64,
    pub max_video_duration: Duration,
    pub max_derivative_bytes: u64,
    pub max_process_memory_bytes: u64,
    pub process_timeout: Duration,
    pub max_process_output_bytes: usize,
    pub process_threads: u16,
}

impl Default for CodecLimits {
    fn default() -> Self {
        let attachment_limits = RequestAttachmentLimits::default();
        Self {
            max_source_bytes: attachment_limits
                .max_photo_bytes
                .max(attachment_limits.max_video_bytes),
            max_image_source_bytes: attachment_limits.max_photo_bytes,
            max_video_source_bytes: attachment_limits.max_video_bytes,
            max_image_pixels: attachment_limits.max_photo_pixels,
            max_video_pixels: 35_389_440,
            max_video_duration: Duration::from_secs(attachment_limits.max_video_duration_seconds),
            max_derivative_bytes: 500 * 1024 * 1024,
            max_process_memory_bytes: 1536 * 1024 * 1024,
            process_timeout: Duration::from_secs(15 * 60),
            max_process_output_bytes: 1024 * 1024,
            process_threads: 2,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CodecPrograms {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub heif_convert: PathBuf,
    pub heif_info: PathBuf,
}

impl CodecPrograms {
    pub(crate) fn from_env() -> Self {
        Self {
            ffmpeg: env_path("SCOPE_MEDIA_FFMPEG", "ffmpeg"),
            ffprobe: env_path("SCOPE_MEDIA_FFPROBE", "ffprobe"),
            heif_convert: env_path("SCOPE_MEDIA_HEIF_CONVERT", "heif-convert"),
            heif_info: env_path("SCOPE_MEDIA_HEIF_INFO", "heif-info"),
        }
    }
}

const PHOTO_CONCURRENCY: &str = "SCOPE_MEDIA_PHOTO_CONCURRENCY";
const GENERAL_CONCURRENCY: &str = "SCOPE_MEDIA_GENERAL_CONCURRENCY";
const PROCESS_THREADS: &str = "SCOPE_MEDIA_PROCESS_THREADS";
const MAX_STORAGE_OPERATIONS: &str = "SCOPE_MEDIA_MAX_STORAGE_OPERATIONS";

#[derive(Clone)]
pub(crate) struct WorkerSettings {
    pub metadata_pool: MetadataPoolConfig,
    pub health_port: u16,
    pub scratch_root: PathBuf,
    pub poll_interval: Duration,
    pub lease_duration: Duration,
    pub concurrency: WorkerConcurrency,
    pub codec_programs: CodecPrograms,
    pub codec_limits: CodecLimits,
}

impl WorkerSettings {
    pub(crate) fn from_env() -> anyhow::Result<Self> {
        let concurrency = WorkerConcurrency::from_env(env::var)?;
        Ok(Self {
            metadata_pool: env::metadata_pool_config(env::var)?,
            health_port: env::parse(env::var, "PORT")?.unwrap_or(DEFAULT_HEALTH_PORT),
            scratch_root: env_path("SCOPE_MEDIA_SCRATCH_DIR", "/tmp/scope-media-worker"),
            poll_interval: Duration::from_secs(1),
            lease_duration: Duration::from_secs(120),
            concurrency,
            codec_programs: CodecPrograms::from_env(),
            codec_limits: CodecLimits {
                process_threads: concurrency.process_threads,
                ..CodecLimits::default()
            },
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WorkerConcurrency {
    pub photo_lanes: usize,
    pub general_lanes: usize,
    pub process_threads: u16,
    pub storage_operations: usize,
}

impl WorkerConcurrency {
    fn from_env(env: impl Fn(&str) -> anyhow::Result<Option<String>>) -> anyhow::Result<Self> {
        let photo_lanes = env::bounded_positive(&env, PHOTO_CONCURRENCY, 64)?.unwrap_or(2);
        let general_lanes = env::bounded_positive(&env, GENERAL_CONCURRENCY, 64)?.unwrap_or(2);
        Ok(Self {
            photo_lanes,
            general_lanes,
            process_threads: env::bounded_positive(&env, PROCESS_THREADS, 64)?.unwrap_or(2),
            storage_operations: env::bounded_positive(&env, MAX_STORAGE_OPERATIONS, 1024)?
                .unwrap_or((photo_lanes + general_lanes) * 2),
        })
    }
}

fn env_path(name: &str, default: &str) -> PathBuf {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrency_defaults_to_two_lanes_each_with_storage_for_both() {
        assert_eq!(
            WorkerConcurrency::from_env(env::fixed(&[])).unwrap(),
            WorkerConcurrency {
                photo_lanes: 2,
                general_lanes: 2,
                process_threads: 2,
                storage_operations: 8,
            }
        );
    }

    #[test]
    fn storage_operations_follow_custom_lanes_unless_set() {
        let scaled = WorkerConcurrency::from_env(env::fixed(&[
            (PHOTO_CONCURRENCY, " 6 "),
            (GENERAL_CONCURRENCY, "3"),
            (PROCESS_THREADS, "4\n"),
        ]))
        .unwrap();
        assert_eq!(
            scaled,
            WorkerConcurrency {
                photo_lanes: 6,
                general_lanes: 3,
                process_threads: 4,
                storage_operations: 18,
            }
        );

        let minimal = WorkerConcurrency::from_env(env::fixed(&[
            (PHOTO_CONCURRENCY, "1"),
            (GENERAL_CONCURRENCY, "1"),
        ]))
        .unwrap();
        assert_eq!(minimal.storage_operations, 4);

        let pinned = WorkerConcurrency::from_env(env::fixed(&[
            (PHOTO_CONCURRENCY, "6"),
            (MAX_STORAGE_OPERATIONS, " 5 "),
        ]))
        .unwrap();
        assert_eq!(pinned.storage_operations, 5);
    }

    #[test]
    fn concurrency_rejects_values_outside_bounds() {
        let ceiling = WorkerConcurrency::from_env(env::fixed(&[
            (PHOTO_CONCURRENCY, "64"),
            (GENERAL_CONCURRENCY, "64"),
            (PROCESS_THREADS, "64"),
        ]))
        .unwrap();
        assert_eq!(ceiling.storage_operations, 256);
        for (name, above_max) in [
            (PHOTO_CONCURRENCY, "65"),
            (GENERAL_CONCURRENCY, "65"),
            (PROCESS_THREADS, "65"),
            (MAX_STORAGE_OPERATIONS, "1025"),
        ] {
            for invalid in ["0", "-1", "two", above_max] {
                let error =
                    WorkerConcurrency::from_env(env::fixed(&[(name, invalid)])).unwrap_err();
                assert!(error.to_string().contains(name), "{error}");
            }
        }
    }
}
