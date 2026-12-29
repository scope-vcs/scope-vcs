use crate::{
    DeviceLoginStatus, FileChangeKind, HistoryEntryKind, ReviewFileContentResponse,
    ReviewFileDiffFormat, ViewId, ViewsTransition, ZoneId,
};

contract_types! {
    pub struct DeviceLoginCompleteResponse {
        pub status: DeviceLoginStatus,
    }

    pub struct BrowserLoginCompleteResponse {
        pub callback_url: String,
    }

    pub struct CliExchangeGrantResponse {
        pub exchange_token: String,
        pub expires_at_unix: u64,
    }

    pub struct CliSessionsResponse {
        pub sessions: Vec<CliSessionResponse>,
    }

    pub struct CliSessionResponse {
        pub id: String,
        pub label: String,
        pub created_at_unix: u64,
        pub last_used_at_unix: Option<u64>,
        pub expires_at_unix: u64,
    }

    pub struct ConnectedAgentsResponse {
        pub agents: Vec<ConnectedAgentResponse>,
    }

    pub struct ConnectedAgentResponse {
        pub client_id: String,
        pub name: Option<String>,
        pub last_used_at_unix: u64,
        pub revoked: bool,
    }

    pub struct SetAgentAccessRequest {
        pub client_id: String,
        pub allowed: bool,
    }

    pub struct DeleteRepoResponse {
        pub id: String,
        pub deleted: bool,
    }

    pub struct HistoryPageRequest {
        pub feed: Option<HistoryFeed>,
        pub view: Option<ViewId>,
        pub before: Option<String>,
        pub search: Option<String>,
    }

    pub struct HistoryEntryRequest {
        pub view: Option<ViewId>,
    }

    pub struct HistoryEntryFileDiffRequest {
        pub commit_oid: Option<String>,
        pub visibility_change: Option<String>,
        pub view: Option<ViewId>,
        pub path: String,
        pub format: Option<ReviewFileDiffFormat>,
    }

    pub struct RequestFileDiffRequest {
        pub path: String,
        pub format: Option<ReviewFileDiffFormat>,
    }

    pub struct RepoFileContentRequest {
        pub path: String,
        pub view: Option<ViewId>,
        pub request: Option<String>,
        pub update: Option<String>,
    }

    pub struct RepoFilesRequest {
        pub view: Option<ViewId>,
        pub request: Option<String>,
        pub update: Option<String>,
    }

    pub struct RepoLanguagesRequest {
        pub view: Option<ViewId>,
    }

    pub struct HistoryPageResponse {
        pub feed: HistoryFeed,
        pub view: ViewId,
        pub repo_id: String,
        pub generation: String,
        pub head_oid: Option<String>,
        pub entries: Vec<HistoryEntrySummaryResponse>,
        pub next_cursor: Option<String>,
    }

    pub struct HistoryEntrySummaryResponse {
        pub occurred_at_unix: Option<i64>,
        pub id: String,
        pub source_id: String,
        pub parent_id: Option<String>,
        pub kind: HistoryEntryKind,
        pub author: Option<String>,
        pub message: String,
        pub file_change_count: usize,
        pub visibility_summary: HistoryVisibilitySummaryResponse,
        pub views: Option<ViewsTransition>,
    }

    pub struct HistoryEntryDetailResponse {
        pub native_commits: Option<HistoryNativeCommitsResponse>,
        pub view: ViewId,
        pub repo_id: String,
        pub occurred_at_unix: Option<i64>,
        pub id: String,
        pub source_id: String,
        pub older_source_id: Option<String>,
        pub newer_source_id: Option<String>,
        pub kind: HistoryEntryKind,
        pub author: Option<String>,
        pub message: String,
        pub file_change_count: usize,
        pub visibility_summary: HistoryVisibilitySummaryResponse,
        pub files: Vec<HistoryEntryFileResponse>,
        pub visibility_changes: Vec<HistoryVisibilityChangeResponse>,
        pub views: Option<ViewsTransition>,
    }

    pub struct HistoryNativeCommitsResponse {
        pub view: ViewId,
        pub commits: Vec<NativeHistoryCommitResponse>,
    }

    pub struct NativeHistoryCommitResponse {
        pub oid: String,
        pub parent_oids: Vec<String>,
        pub tree_oid: String,
        pub author: String,
        pub message: String,
        pub occurred_at_unix: i64,
        pub files: Vec<HistoryEntryFileResponse>,
    }

    pub struct HistoryVisibilitySummaryResponse {
        pub entered_count: usize,
        pub left_count: usize,
    }

    pub struct HistoryVisibilityChangeResponse {
        pub id: String,
        pub file: Option<HistoryEntryFileResponse>,
        pub path: String,
        pub old_label: ZoneId,
        pub new_label: ZoneId,
    }

    pub struct HistoryEntryFileResponse {
        pub path: String,
        pub kind: FileChangeKind,
        pub old_mode: Option<String>,
        pub new_mode: Option<String>,
        pub old_oid: Option<String>,
        pub new_oid: Option<String>,
        pub label: ZoneId,
    }

    pub struct RepoFileResponse {
        pub path: String,
        pub oid: String,
        pub tracked: bool,
        pub label: ZoneId,
    }

    pub struct RepoLanguageResponse {
        pub name: String,
        pub color: String,
        pub bytes: u64,
    }

    pub struct RepoFileContentResponse {
        pub path: String,
        pub oid: String,
        pub label: ZoneId,
        pub size_bytes: u64,
        pub content: ReviewFileContentResponse,
    }

    #[derive(Copy, Default, Eq, PartialEq)]
    #[serde(rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(rename_all = "snake_case"))]
    pub enum HistoryFeed {
        #[default]
        Updates,
        All,
        Visibility,
    }
}
