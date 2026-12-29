use crate::{
    config::{MAX_RECEIVE_PACK_BYTES, parse_positive_usize_env, parse_usize_env},
    downloads::{Download, DownloadClient, DownloadSlots, Downloads},
    error::ApiError,
    git::GitTransferLimits,
    keyed_slots::KeyedSlots,
    vcs::keyed_locks::KeyedLocks,
};
use std::{
    convert::Infallible,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::sync::{OwnedMutexGuard, OwnedSemaphorePermit, Semaphore};

const FIRST_GIT_COPY_CONCURRENCY: usize = 1;
const LONG_HISTORY_CONCURRENCY: usize = 2;
const CHECK_LIST_CONCURRENCY: usize = 2;
const PUSH_TURN_WAIT: Duration = Duration::from_secs(10);
const SLOWEST_COMPLETING_TRANSFER_BYTES_PER_SEC: usize = 150 * 1024;
const SLOWEST_COMPLETING_PACK_PROCESSING_BYTES_PER_SEC: usize = 2 * 1024 * 1024;
const LOG_SEARCH_CONCURRENCY: usize = 4;
const LOG_SEARCH_TIME: Duration = Duration::from_secs(2);

#[derive(Clone, Debug)]
pub(crate) struct RuntimeBudgetConfig {
    receive_pack_concurrency: usize,
    upload_pack_concurrency: usize,
    native_vcs_write_concurrency: usize,
    pushes_per_repository: usize,
    pushes_per_person: usize,
    native_vcs_read_concurrency: usize,
    download_concurrency: usize,
    git_command_timeout: Duration,
    lfs_search_timeout: Duration,
    git_transfer_limits: GitTransferLimits,
    git_admission_wait: Duration,
    log_search_time: Duration,
}

impl RuntimeBudgetConfig {
    fn download_slots(&self) -> DownloadSlots {
        DownloadSlots {
            started: self.download_concurrency,
            being_written: self
                .upload_pack_concurrency
                .min(self.native_vcs_read_concurrency),
        }
    }

    pub(crate) fn from_env() -> anyhow::Result<Self> {
        Self::load(parse_positive_usize_env, parse_usize_env)
    }

    fn load<E>(
        positive: impl Fn(&str, usize) -> Result<usize, E>,
        any: impl Fn(&str, usize) -> Result<usize, E>,
    ) -> Result<Self, E> {
        let secs = |name: &str, default: usize| {
            positive(name, default).map(|secs| Duration::from_secs(secs as u64))
        };
        Ok(Self {
            receive_pack_concurrency: positive("SCOPE_GIT_RECEIVE_PACK_CONCURRENCY", 16)?,
            upload_pack_concurrency: positive("SCOPE_GIT_UPLOAD_PACK_CONCURRENCY", 16)?,
            native_vcs_write_concurrency: positive("SCOPE_NATIVE_VCS_WRITE_CONCURRENCY", 16)?,
            pushes_per_repository: positive("SCOPE_PUSHES_PER_REPOSITORY", 12)?,
            pushes_per_person: positive("SCOPE_PUSHES_PER_PERSON", 8)?,
            native_vcs_read_concurrency: positive("SCOPE_NATIVE_VCS_READ_CONCURRENCY", 16)?,
            download_concurrency: positive("SCOPE_DOWNLOAD_CONCURRENCY", 128)?,
            git_command_timeout: secs("SCOPE_GIT_COMMAND_TIMEOUT_SECS", 30)?,
            lfs_search_timeout: secs("SCOPE_GIT_LFS_SEARCH_TIMEOUT_SECS", 5)?,
            git_transfer_limits: GitTransferLimits {
                idle: secs("SCOPE_GIT_TRANSFER_IDLE_TIMEOUT_SECS", 120)?,
                pack_processing: secs(
                    "SCOPE_GIT_PACK_PROCESSING_TIMEOUT_SECS",
                    MAX_RECEIVE_PACK_BYTES
                        .div_ceil(SLOWEST_COMPLETING_PACK_PROCESSING_BYTES_PER_SEC),
                )?,
                total: secs(
                    "SCOPE_GIT_TRANSFER_TIMEOUT_SECS",
                    MAX_RECEIVE_PACK_BYTES.div_ceil(SLOWEST_COMPLETING_TRANSFER_BYTES_PER_SEC),
                )?,
            },
            git_admission_wait: Duration::from_millis(
                any("SCOPE_GIT_ADMISSION_WAIT_MS", 2_000)? as u64
            ),
            log_search_time: LOG_SEARCH_TIME,
        })
    }
}

impl Default for RuntimeBudgetConfig {
    fn default() -> Self {
        let keep = |_: &str, default| Ok::<_, Infallible>(default);
        let Ok(config) = Self::load(keep, keep);
        config
    }
}

pub(crate) struct RuntimeBudgets {
    receive_pack: Arc<Semaphore>,
    upload_pack: Arc<Semaphore>,
    native_vcs_write: Arc<Semaphore>,
    check_lists: Arc<Semaphore>,
    check_lists_per_person: KeyedSlots<String>,
    repository_pushes: KeyedSlots<String>,
    pushes_of_person: KeyedSlots<String>,
    native_vcs_read: Arc<Semaphore>,
    first_git_copy: Arc<Semaphore>,
    downloads: Downloads,
    long_history: Arc<Semaphore>,
    github_main_sync: Arc<Semaphore>,
    long_history_turns: KeyedLocks,
    log_searches: Arc<Semaphore>,
    log_searches_per_person: KeyedSlots<String>,
    config: RuntimeBudgetConfig,
}

impl RuntimeBudgets {
    pub(crate) fn from_env() -> anyhow::Result<Self> {
        Ok(Self::from_config(RuntimeBudgetConfig::from_env()?))
    }

    pub(crate) fn from_config(config: RuntimeBudgetConfig) -> Self {
        let slots = |permits| Arc::new(Semaphore::new(permits));
        Self {
            receive_pack: slots(config.receive_pack_concurrency),
            upload_pack: slots(config.upload_pack_concurrency),
            native_vcs_write: slots(config.native_vcs_write_concurrency),
            check_lists: slots(CHECK_LIST_CONCURRENCY),
            check_lists_per_person: KeyedSlots::new(1),
            repository_pushes: KeyedSlots::new(config.pushes_per_repository),
            pushes_of_person: KeyedSlots::new(config.pushes_per_person),
            native_vcs_read: slots(config.native_vcs_read_concurrency),
            first_git_copy: slots(FIRST_GIT_COPY_CONCURRENCY),
            downloads: Downloads::new(
                config.download_slots(),
                config.git_admission_wait,
                config.git_transfer_limits,
            ),
            long_history: slots(LONG_HISTORY_CONCURRENCY),
            github_main_sync: slots(1),
            long_history_turns: KeyedLocks::default(),
            log_searches: slots(LOG_SEARCH_CONCURRENCY),
            log_searches_per_person: KeyedSlots::new(1),
            config,
        }
    }

    pub(crate) async fn admit_receive_pack(&self) -> Result<RuntimePermit, ApiError> {
        self.admit(&self.receive_pack, "Git receive-pack").await
    }

    pub(crate) async fn admit_upload_pack(&self) -> Result<RuntimePermit, ApiError> {
        self.admit(&self.upload_pack, "Git upload-pack").await
    }

    pub(crate) async fn admit_log_search(
        &self,
        user_id: &str,
    ) -> Result<LogSearchPermit, ApiError> {
        let person = self.log_searches_per_person.of(user_id.to_string());
        let turn = self.admit(&person, "Build log search").await?;
        let search = self.admit(&self.log_searches, "Build log search").await?;
        Ok(LogSearchPermit {
            _search: search,
            _turn: turn,
        })
    }

    pub(crate) fn log_search_time(&self) -> Duration {
        self.config.log_search_time
    }

    pub(crate) async fn admit_check_list(
        &self,
        user_id: &str,
    ) -> Result<CheckListPermit, ApiError> {
        let person = self.check_lists_per_person.of(user_id.to_string());
        let until_sent = self.admit(&person, "Checks list").await?;
        let making = self.admit(&self.check_lists, "Checks list").await?;
        Ok(CheckListPermit { making, until_sent })
    }

    pub(crate) async fn admit_push(
        &self,
        repo_id: &str,
        user_id: &str,
    ) -> Result<PushPermit, ApiError> {
        let person = self.pushes_of_person.of(user_id.to_string());
        let own_turn = Self::admit_within(PUSH_TURN_WAIT, &person, "Personal push").await?;
        let repository = self.repository_pushes.of(repo_id.to_string());
        let turn = Self::admit_within(PUSH_TURN_WAIT, &repository, "Repository push").await?;
        let write = self
            .admit(&self.native_vcs_write, "Native VCS write")
            .await?;
        Ok(PushPermit {
            _write: write,
            _turn: turn,
            _own_turn: own_turn,
        })
    }

    #[cfg(test)]
    pub(crate) fn with_one_push_per_person() -> Self {
        Self::from_config(RuntimeBudgetConfig {
            pushes_per_person: 1,
            ..RuntimeBudgetConfig::default()
        })
    }

    #[cfg(test)]
    pub(crate) fn with_two_writers() -> Self {
        Self::from_config(RuntimeBudgetConfig {
            native_vcs_write_concurrency: 2,
            pushes_per_repository: 1,
            ..RuntimeBudgetConfig::default()
        })
    }

    pub(crate) async fn admit_download(
        &self,
        client: DownloadClient,
    ) -> Result<Download, ApiError> {
        self.downloads.admit(client).await
    }

    #[cfg(test)]
    pub(crate) fn without_waiting() -> Self {
        Self::from_config(RuntimeBudgetConfig {
            git_admission_wait: Duration::ZERO,
            log_search_time: Duration::ZERO,
            ..RuntimeBudgetConfig::default()
        })
    }

    #[cfg(test)]
    pub(crate) fn with_one_reader() -> Self {
        Self::from_config(RuntimeBudgetConfig {
            upload_pack_concurrency: 1,
            native_vcs_read_concurrency: 1,
            download_concurrency: 4,
            ..RuntimeBudgetConfig::default()
        })
    }

    #[cfg(test)]
    pub(crate) fn with_lfs_search_timeout(lfs_search_timeout: Duration) -> Self {
        Self::from_config(RuntimeBudgetConfig {
            lfs_search_timeout,
            ..RuntimeBudgetConfig::default()
        })
    }

    #[cfg(test)]
    pub(crate) fn free_download_slots(&self) -> usize {
        self.downloads.free_slots()
    }

    #[cfg(test)]
    pub(crate) fn close_native_reads(&self) {
        self.native_vcs_read.close();
    }

    pub(crate) async fn admit_native_vcs_read(&self) -> Result<RuntimePermit, ApiError> {
        self.admit(&self.native_vcs_read, "Native VCS object read")
            .await
    }

    pub(crate) async fn admit_first_git_copy(&self) -> Result<FirstGitCopyPermit, ApiError> {
        let turn = self.admit(&self.first_git_copy, "First Git copy").await?;
        let read = self.admit_native_vcs_read().await?;
        Ok(FirstGitCopyPermit {
            _read: read,
            _turn: turn,
        })
    }

    pub(crate) async fn admit_long_history(&self, repo_id: &str) -> Result<LongHistory, ApiError> {
        let turn = self.long_history_turns.get(repo_id).try_lock_owned();
        let turn = turn.map_err(|_| {
            ApiError::too_many_requests(
                "another clone of this repository is catching up on a long history; retry later",
            )
        })?;
        let permit = self.admit(&self.long_history, "Long Git history").await?;
        Ok(LongHistory {
            _permit: permit,
            _turn: turn,
        })
    }

    pub(crate) async fn github_main_sync_turn(&self) -> GitHubMainSyncTurn {
        let slot = self.github_main_sync.clone();
        GitHubMainSyncTurn {
            held: slot.clone().acquire_owned().await.ok(),
            slot,
        }
    }

    pub(crate) fn git_command_timeout(&self) -> Duration {
        self.config.git_command_timeout
    }

    pub(crate) fn lfs_search_timeout(&self) -> Duration {
        self.config.lfs_search_timeout
    }

    pub(crate) fn git_transfer_limits(&self) -> GitTransferLimits {
        self.config.git_transfer_limits
    }

    pub(crate) fn default_git_command_timeout() -> Duration {
        static DEFAULT_GIT_COMMAND_TIMEOUT: OnceLock<Duration> = OnceLock::new();
        *DEFAULT_GIT_COMMAND_TIMEOUT.get_or_init(|| {
            RuntimeBudgetConfig::from_env()
                .unwrap_or_default()
                .git_command_timeout
        })
    }

    async fn admit(
        &self,
        semaphore: &Arc<Semaphore>,
        operation: &str,
    ) -> Result<RuntimePermit, ApiError> {
        Self::admit_within(self.config.git_admission_wait, semaphore, operation).await
    }

    async fn admit_within(
        wait: Duration,
        semaphore: &Arc<Semaphore>,
        operation: &str,
    ) -> Result<RuntimePermit, ApiError> {
        tokio::time::timeout(wait, semaphore.clone().acquire_owned())
            .await
            .ok()
            .and_then(Result::ok)
            .map(|permit| RuntimePermit { _permit: permit })
            .ok_or_else(|| {
                tracing::warn!(operation, "runtime capacity admission timed out");
                ApiError::too_many_requests(format!(
                    "{operation} capacity is exhausted; retry later"
                ))
            })
    }
}

pub(crate) struct GitHubMainSyncTurn {
    slot: Arc<Semaphore>,
    held: Option<OwnedSemaphorePermit>,
}

impl GitHubMainSyncTurn {
    pub(crate) async fn lend_during<T>(&mut self, download: impl Future<Output = T>) -> T {
        self.held = None;
        let downloaded = download.await;
        self.held = self.slot.clone().acquire_owned().await.ok();
        downloaded
    }
}

pub(crate) struct LongHistory {
    _permit: RuntimePermit,
    _turn: OwnedMutexGuard<()>,
}

pub(crate) struct RuntimePermit {
    _permit: OwnedSemaphorePermit,
}

pub(crate) struct LogSearchPermit {
    _search: RuntimePermit,
    _turn: RuntimePermit,
}

pub(crate) struct CheckListPermit {
    pub(crate) making: RuntimePermit,
    pub(crate) until_sent: RuntimePermit,
}

pub(crate) struct FirstGitCopyPermit {
    _read: RuntimePermit,
    _turn: RuntimePermit,
}

pub(crate) struct PushPermit {
    _write: RuntimePermit,
    _turn: RuntimePermit,
    _own_turn: RuntimePermit,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn pushes_leave_places_for_other_people() {
        let budgets = RuntimeBudgets::from_config(RuntimeBudgetConfig::default());
        let mut held = Vec::new();
        while let Ok(push) = budgets
            .admit_push(&format!("repo-{}", held.len()), "ana")
            .await
        {
            held.push(push);
        }
        assert!(budgets.admit_push("repo-0", "bo").await.is_ok());
        held.pop();
        assert!(budgets.admit_push("repo-0", "ana").await.is_ok());
    }
}
