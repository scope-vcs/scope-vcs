import type {
  AccountSessionResponse,
  ApproveRequestChecksRequest,
  CommitFileResponse,
  ConnectGitHubRepositoryRequest,
  GitHubAuthorizeRequest,
  GitHubSetupRequest,
  ImportGitHubRepositoryRequest,
  SetGitHubMainPublicationRequest,
  SetGitHubMainSyncRequest,
  SetGitHubRequiredChecksRequest,
  SetGitHubReviewBotsRequest,
  SetGitHubReviewBotPullRequestsRequest,
  SetGitHubReviewRequestCommentRequest,
  SetGitHubRunImportCountRequest,
  StartGitHubIssueImportRequest,
  HistoryEntryFileDiffRequest,
  HistoryEntryRequest,
  HistoryPageRequest,
  OwnerProfileResponse,
  ViewId,
  RepoFileResponse,
  RepoSummaryResponse,
  RepositoryAccessResponse,
  RepositoryMemberPermissions,
  ReviewFileDiffResponse,
  UpdateRepoMetadataRequest,
  ZoneId,
} from './types.generated'

export type VisibilityState = ZoneId

export type CommitSummary = {
  projected_id: string
  logical_commit_id: string
  author: string | null
  message: string
  change_count: number
}
export type CommitDetail = CommitSummary & {
  view: ViewId
  files_truncated: boolean
  repo_id: string
  files: CommitFileResponse[]
}

export type ReviewDiffBinarySide = {
  label: 'New' | 'Old'
  oid: string
  sizeBytes: number
}

export type ReviewDiffTextSide = {
  content: string
  label: 'New' | 'Old'
  truncated: boolean
}

export type ReviewDiffOmittedReason = 'hunks' | 'input' | 'lines' | 'output'

export type ReviewDiffRenderBudget = 'full' | 'standard'

export type ReviewPlainDiffRow = {
  kind: 'addition' | 'context' | 'deletion' | 'gap'
  line: number | null
  text: string
}

export type ReviewPlainDiff = { lineCount: number; rows: ReviewPlainDiffRow[] }

export type ReviewDiffPresentation =
  | { kind: 'binary'; sides: ReviewDiffBinarySide[] }
  | { kind: 'empty' }
  | { html: string; kind: 'html'; plain?: ReviewPlainDiff }
  | {
      binary: ReviewDiffBinarySide[]
      kind: 'mixed'
      text: ReviewDiffTextSide[]
    }
  | {
      budget: ReviewDiffRenderBudget
      kind: 'omitted'
      reason: ReviewDiffOmittedReason
    }

export type ReviewFileDiff = Pick<
  ReviewFileDiffResponse,
  'kind' | 'new_mode' | 'old_mode' | 'old_path' | 'path'
> & {
  presentation: ReviewDiffPresentation
}

export type RepoContent = {
  clone_remote_url: string
  files: RepoListedFile[]
}

export type RepoListedFile = Pick<RepoFileResponse, 'path' | 'label'>

export type RepoFileListPayload = Omit<RepoContent, 'files'> & { packed_files: string }

export type RepoFileSummary = {
  file_count: number
  landing_path: string | null
}

export type ReadableRepoSummary = RepoSummaryResponse & {
  access: RepositoryAccessResponse & { view: ViewId }
}

export type RepoLiveState = {
  api_url: string
  clerk_token_template: string
  event_stream_url: string
  loaded_at_unix_ms: number
  repo: ReadableRepoSummary
}

export type RepoParams = {
  owner: string
  repo: string
}

export type UpdateRepoMetadataInput = RepoParams & UpdateRepoMetadataRequest

export type RunActionInput = RepoParams & {
  run_id: string
}

export type ProfileState = CliInstallState & {
  account: AccountSessionResponse
  profile: OwnerProfileResponse
}

export type CliInstallCommands = {
  posix: string
  windows: string
}

export type CliPlatform = keyof CliInstallCommands

export type CliInstallState = {
  cliInstallCommands: CliInstallCommands
  initialCliPlatform: CliPlatform
}

export type CreateRepoInviteInput = RepoParams & {
  email: string
  permissions: RepositoryMemberPermissions
}

export type UpdateRepoMemberInput = RepoParams & {
  member_user_id: string
  permissions: RepositoryMemberPermissions
}

export type DeleteRepoMemberInput = RepoParams & {
  member_user_id: string
}

export type RepoInviteInput = RepoParams & {
  invite_id: string
}

export type GitHubSetupInput = GitHubSetupRequest

export type ImportGitHubRepositoryInput = ImportGitHubRepositoryRequest

export type RepoGitHubAuthorizeInput = RepoParams & GitHubAuthorizeRequest

export type ConnectRepoGitHubInput = RepoParams & ConnectGitHubRepositoryRequest

export type ApproveRequestChecksInput = RequestParams & ApproveRequestChecksRequest

export type SetRepoGitHubRequiredChecksInput = RepoParams & SetGitHubRequiredChecksRequest

export type SetRepoGitHubReviewBotsInput = RepoParams & SetGitHubReviewBotsRequest

export type SetRepoGitHubRunImportCountInput = RepoParams & SetGitHubRunImportCountRequest

export type StartRepoGitHubIssueImportInput = RepoParams & StartGitHubIssueImportRequest

export type SetRepoGitHubReviewBotPullRequestsInput = RepoParams & SetGitHubReviewBotPullRequestsRequest

export type SetRepoGitHubReviewRequestCommentInput = RepoParams & SetGitHubReviewRequestCommentRequest

export type SetRepoGitHubMainPublicationInput = RepoParams & SetGitHubMainPublicationRequest

export type SetRepoGitHubMainSyncInput = RepoParams & SetGitHubMainSyncRequest

export type RepoGitHubWorkflowRunsInput = RepoParams & {
  workflow?: string
  after?: string
}

export type RepoGitHubWorkflowRunInput = RunActionInput & {
  held_log_job_id?: string | null
}

export type RepoGitHubWorkflowJobLogInput = RunActionInput & {
  job_id: string
}

export type RepoInviteTokenInput = {
  token: string
}

export type HistoryPageInput = RepoParams & HistoryPageRequest
export type HistoryEntryDetailInput = RepoParams & HistoryEntryRequest & {
  entry: string
}
export type HistoryEntryFileDiffInput = RepoParams & Omit<HistoryEntryFileDiffRequest, 'commit_oid' | 'format'> & {
  budget: ReviewDiffRenderBudget
  entry: string
}

export type RequestParams = RepoParams & {
  request_id: string
}
