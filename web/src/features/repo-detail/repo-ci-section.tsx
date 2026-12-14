import type {
  GitHubAuthorizeResponse,
  GitHubChecksResponse,
  GitHubConnectionResponse,
  GitHubConnectionTestResponse,
  GitHubConnectionTestResultResponse,
  GitHubReviewBotRequest,
  ViewId,
  GitHubDisconnectReasonResponse,
} from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { TextSkeleton } from '@/components/ui/skeleton'
import type { CachedResource } from '@/lib/use-cached-resource'
import { cn } from '@/lib/utils'
import { LoaderCircle, Plug, CircleCheck, CircleX } from 'lucide-react'
import { Link } from '@tanstack/react-router'
import { useState, type ReactNode, useId } from 'react'
import { openGitHubAuthorization } from '../github/github-authorization'
import { CiStatus, CiStrip, CiLedgerNote, CiLedgerRow } from './repo-ci-ledger'
import { RepoGitHubImports } from './repo-github-imports'
import { RepoGitHubWorkflows } from './repo-github-workflows'
import { useRepoViews } from './repo-layout-context'
import { RepoRequiredChecks } from './repo-required-checks'
import { RepoReviewBots } from './repo-review-bots'
import { CiSection } from './repo-settings-sections'
import { useSettingsAction } from './use-settings-action'
import { GitHubChangeDialog, GitHubSharing } from './repo-github-sharing'
import { formatUnixDateUtc, formatUnixMonthDay } from '../../lib/date-format'
import { Switch } from '@/components/ui/switch'

export type RepoCiActions = {
  confirmPublic: () => Promise<GitHubConnectionResponse>
  disconnect: () => Promise<GitHubConnectionResponse>
  setMainPublication: (enabled: boolean) => Promise<GitHubConnectionResponse>
  setRequiredChecks: (names: string[]) => Promise<GitHubConnectionResponse>
  setReviewBots: (bots: GitHubReviewBotRequest[]) => Promise<GitHubConnectionResponse>
  setReviewBotPullRequests: (enabled: boolean) => Promise<GitHubConnectionResponse>
  setReviewRequestComment: (comment: string) => Promise<GitHubConnectionResponse>
  setRunImportCount: (count: number) => Promise<GitHubConnectionResponse>
  startAuthorization: () => Promise<GitHubAuthorizeResponse>
  startIssueImport: (view: ViewId) => Promise<GitHubConnectionResponse>
  startRunImport: () => Promise<GitHubConnectionResponse>
  testConnection: () => Promise<GitHubConnectionTestResponse>
}

type RepoCiSectionProps = RepoCiActions & {
  checks: CachedResource<GitHubChecksResponse>
  github: GitHubConnectionResponse | null
}

export function RepoCiSection(props: RepoCiSectionProps) {
  return <RepoCiSettings key={githubConnectionKey(props.github)} {...props} />
}

function RepoCiSettings({
  checks,
  confirmPublic,
  disconnect,
  github,
  setMainPublication,
  setRequiredChecks,
  setReviewBots,
  setReviewBotPullRequests,
  setReviewRequestComment,
  setRunImportCount,
  startAuthorization,
  startIssueImport,
  startRunImport,
  testConnection,
}: RepoCiSectionProps) {
  const { act, errorAlert, pending } = useSettingsAction<'connect' | 'disconnect' | 'confirm' | 'test'>()
  const [testResults, setTestResults] = useState<GitHubConnectionTestResultResponse[] | null>(null)
  const views = useRepoViews()
  const [disconnecting, setDisconnecting] = useState(false)
  const connect = () =>
    act('connect', 'GitHub could not be opened', () => openGitHubAuthorization(startAuthorization), true)
  const runTest = () => act('test', 'The connection could not be tested', async () => {
    const { results } = await testConnection()
    setTestResults(results)
  })

  if (!github) {
    return (
      <CiSection>
        <TextSkeleton length="long" />
      </CiSection>
    )
  }

  const view = githubConnectionView(github)
  const connection = github.connection
  const spinner = <LoaderCircle className="size-3.5 animate-spin" />
  const connectButton = (label: string) => (
    <Button disabled={pending !== null} onClick={() => void connect()} size="sm" type="button">
      {pending === 'connect' ? spinner : <Plug className="size-3.5" />}
      <span>{label}</span>
    </Button>
  )
  const repositoryLink = (name: string, url: string) => (
    <a className="min-w-0 font-mono text-[13px] font-medium text-foreground underline-offset-4 hover:underline" href={url} rel="noreferrer" target="_blank">
      {name}
    </a>
  )
  const linked = view.kind === 'connected' || view.kind === 'disconnected'

  return (
    <CiSection>
      <div className="space-y-4 text-sm">
        {view.kind === 'unconfigured' && (
          <CiHeader dot="muted">
            <span className="text-muted-foreground">GitHub is not configured on this server.</span>
          </CiHeader>
        )}

        {view.kind === 'not_connected' && (
          <CiHeader actions={connectButton('Connect GitHub')} dot="muted">
            <span className="text-muted-foreground">Connect GitHub to run Actions workflows on requests.</span>
          </CiHeader>
        )}

        {view.kind === 'connected' && (
          <CiHeader
            actions={(
              <>
                <Link
                  className="py-1.5 text-[13px] font-medium text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
                  from="/$owner/$repo/settings"
                  to="/$owner/$repo/runs"
                >
                  View runs
                </Link>
                <Button
                  aria-label="Test connection"
                  disabled={pending !== null}
                  onClick={() => void runTest()}
                  size="sm"
                  type="button"
                  variant="secondary"
                >
                  {pending === 'test' && spinner}
                  <span>Test<span className="max-[360px]:hidden"> connection</span></span>
                </Button>
                <Button
                  disabled={pending !== null}
                  onClick={() => setDisconnecting(true)}
                  size="sm"
                  type="button"
                  variant="ghost"
                >
                  {pending === 'disconnect' && spinner}
                  <span>Disconnect</span>
                </Button>
              </>
            )}
            dot="success"
          >
            <span className="sr-only">Connected to</span>
            {repositoryLink(view.name, view.url)}
            <CiStatus variant={connection?.public_on_github ? 'warning' : 'neutral'}>
              {connection?.public_on_github ? 'Public' : 'Private'}
            </CiStatus>
            {view.handle && <span className="text-muted-foreground" title={view.detail}>@{view.handle}</span>}
          </CiHeader>
        )}

        {view.kind === 'disconnected' && (
          <CiHeader actions={connectButton('Reconnect')} dot="warning">
            <span className="sr-only">Disconnected from</span>
            {repositoryLink(view.name, view.url)}
            <CiStatus variant="warning">Disconnected</CiStatus>
            <span className="basis-full leading-5 text-muted-foreground">{view.reason}</span>
          </CiHeader>
        )}

        {view.kind === 'connected' && connection && (
          <>
            <GitHubSharing
              canConfirm={github.can_confirm_public}
              connection={connection}
              onConfirm={() => void act('confirm', 'Confirmation failed', confirmPublic)}
              pending={pending !== null}
            />
            {disconnecting && (
              <GitHubChangeDialog
                confirm="Disconnect GitHub"
                destination={view.name}
                onCancel={() => setDisconnecting(false)}
                onConfirm={() => {
                  setDisconnecting(false)
                  void act('disconnect', 'Disconnect failed', disconnect)
                }}
              >
                Scope will stop sending changes to this repository. Disconnecting does not remove copies
                already on GitHub.
              </GitHubChangeDialog>
            )}
          </>
        )}

        {view.kind === 'connected' && testResults && (
          <RepoGitHubConnectionTestResults onDismiss={() => setTestResults(null)} results={testResults} />
        )}

        {errorAlert}

        {linked && (
          <div className="space-y-1 border-t border-border pt-3">
            {view.kind === 'connected' && (
              <RepoGitHubMainPublication github={github} setEnabled={setMainPublication} />
            )}

            {view.kind === 'connected' && <RepoGitHubWorkflows checks={checks} repositoryUrl={view.url} />}

            <RepoRequiredChecks checks={checks.value} github={github} save={setRequiredChecks} />

            {view.kind === 'connected' && (
              <RepoReviewBots
                github={github}
                saveBots={setReviewBots}
                saveComment={setReviewRequestComment}
                setPullRequests={setReviewBotPullRequests}
              />
            )}

            <RepoGitHubImports
              connected={view.kind === 'connected'}
              github={github}
              importIssuesInto={startIssueImport}
              importRuns={startRunImport}
              saveRunCount={setRunImportCount}
              views={views}
            />
          </div>
        )}
      </div>
    </CiSection>
  )
}

const DOT_TONE = {
  muted: 'bg-muted-foreground/60',
  success: 'bg-success',
  warning: 'bg-warning',
} as const

function CiHeader({
  actions,
  children,
  dot,
}: {
  actions?: ReactNode
  children: ReactNode
  dot: keyof typeof DOT_TONE
}) {
  return (
    <div className="flex flex-wrap items-center justify-between gap-2.5">
      <div className="flex min-w-0 flex-[1_1_10rem] items-start gap-2 leading-5">
        <span aria-hidden="true" className={cn('mt-1.5 size-2 shrink-0 rounded-full', DOT_TONE[dot])} />
        <div className="flex min-w-0 flex-wrap items-center gap-2">{children}</div>
      </div>
      {actions && <div className="flex flex-wrap items-center gap-x-2 gap-y-1 sm:gap-x-3">{actions}</div>}
    </div>
  )
}

function githubConnectionKey(github: GitHubConnectionResponse | null) {
  const connection = github?.connection
  return connection
    ? `${connection.github_full_name}:${connection.connected_at_unix}:${connection.disconnected?.at_unix ?? ''}`
    : null
}

type GitHubConnectionView =
  | { kind: 'unconfigured' }
  | { kind: 'not_connected' }
  | { kind: 'connected'; name: string; url: string; handle: string | null; detail: string }
  | { kind: 'disconnected'; name: string; url: string; reason: string }

function githubConnectionView(github: GitHubConnectionResponse): GitHubConnectionView {
  if (!github.configured) return { kind: 'unconfigured' }
  const connection = github.connection
  if (!connection) return { kind: 'not_connected' }
  const name = connection.github_full_name
  const url = connection.github_url
  if (connection.disconnected) {
    return { kind: 'disconnected', name, url, reason: disconnectReason(connection.disconnected.reason) }
  }
  const handle = connection.connected_by?.handle ?? null
  const by = handle ? ` by @${handle}` : ''
  return {
    kind: 'connected',
    name,
    url,
    handle,
    detail: `Connected${by} on ${formatUnixDateUtc(connection.connected_at_unix)} UTC.`,
  }
}

function disconnectReason(reason: GitHubDisconnectReasonResponse) {
  switch (reason) {
    case 'app_uninstalled':
      return 'The Scope GitHub App was uninstalled from the GitHub account.'
    case 'installation_suspended':
      return 'The Scope GitHub App was suspended on the GitHub account.'
    case 'repository_removed':
      return 'The repository was removed from the Scope GitHub App installation.'
  }
}

function RepoGitHubConnectionTestResults({
  onDismiss,
  results,
}: {
  onDismiss: () => void
  results: GitHubConnectionTestResultResponse[]
}) {
  return (
    <CiStrip className="items-start">
      <ul aria-label="Connection test results" aria-live="polite" className="grid min-w-0 flex-1 gap-1">
        {results.map((result) => (
          <li className="flex gap-2 leading-5" key={result.step}>
            {result.passed
              ? <CircleCheck aria-label="Passed" className="mt-0.5 size-4 shrink-0 text-success-strong" />
              : <CircleX aria-label="Failed" className="mt-0.5 size-4 shrink-0 text-danger-strong" />}
            <span className={result.passed ? 'text-muted-foreground' : 'text-foreground'}>{result.message}</span>
          </li>
        ))}
      </ul>
      <Button className="h-7" onClick={onDismiss} size="sm" type="button" variant="ghost">Dismiss</Button>
    </CiStrip>
  )
}

function RepoGitHubMainPublication({
  github,
  setEnabled,
}: {
  github: GitHubConnectionResponse
  setEnabled: (enabled: boolean) => Promise<unknown>
}) {
  const { act, errorAlert, pending } = useSettingsAction<'publish'>()
  const [review, setReview] = useState(false)
  const blockedReasonId = useId()
  const changePublication = (enabled: boolean) =>
    void act('publish', 'Publishing could not change', () => setEnabled(enabled))
  const view = githubMainPublicationView(github)
  if (!view) return null
  const { summary } = view
  return (
    <CiLedgerRow
      action={(
        <Switch
          aria-describedby={view.blockedReason ? blockedReasonId : undefined}
          aria-label="Publish main to GitHub"
          checked={view.enabled}
          disabled={pending !== null || view.blockedReason !== null}
          onCheckedChange={(enabled) => {
            if (enabled && github.connection?.public_on_github) setReview(true)
            else changePublication(enabled)
          }}
          type="button"
        />
      )}
      label="Publish main"
      value={(
        <span aria-live="polite" className="flex min-w-0 items-center gap-2">
          {summary.commit && <span className="font-mono text-xs text-foreground">{summary.commit}</span>}
          <span className={summary.failed ? 'text-danger-strong' : undefined}>{summary.text}</span>
        </span>
      )}
    >
      {review && !view.blockedReason && !view.enabled && github.connection?.public_on_github && (
        <GitHubChangeDialog
          confirm="Publish main publicly"
          destination={github.connection.github_full_name}
          onCancel={() => setReview(false)}
          onConfirm={() => {
            setReview(false)
            changePublication(true)
          }}
        >
          Anyone can read every file published from main, including private files. Future updates to main
          will also be public. Turning this off later does not remove existing copies.
        </GitHubChangeDialog>
      )}
      {view.blockedReason && <CiLedgerNote id={blockedReasonId}>{view.blockedReason}</CiLedgerNote>}
      {view.attempt && (
        <CiLedgerNote role={view.attempt.failed ? 'alert' : undefined} tone={view.attempt.failed ? 'danger' : 'muted'}>
          {view.attempt.text}
        </CiLedgerNote>
      )}
      {errorAlert && <div className="col-span-full sm:col-start-2">{errorAlert}</div>}
    </CiLedgerRow>
  )
}

const MAIN_PUBLICATION_NOT_ALLOWED =
  'Only a maintainer who reads the full view and can change file visibility can turn this on.'
const MAIN_PUBLICATION_UNCONFIRMED =
  'Review public sharing above before publishing main.'

type GitHubMainPublicationView = {
  enabled: boolean
  blockedReason: string | null
  summary: { commit: string | null; text: string; failed: boolean }
  attempt: { text: string; failed: boolean } | null
}

function githubMainPublicationView(
  github: GitHubConnectionResponse,
): GitHubMainPublicationView | null {
  const connection = github.connection
  if (!github.configured || !connection || connection.disconnected) return null
  const publication = connection.main_publication
  const latest = publication.latest
  const summary = !latest
    ? { commit: null, text: publication.enabled ? 'On' : 'Off', failed: false }
    : {
      commit: latest.commit_oid.slice(0, 7),
      text: latest.state === 'succeeded'
        ? formatUnixMonthDay(latest.updated_at_unix, false)
        : latest.state === 'failed' ? 'Failed' : 'Publishing',
      failed: latest.state === 'failed',
    }
  const attempt = !latest?.error
    ? null
    : latest.state === 'failed'
      ? { text: latest.error, failed: true }
      : { text: `The last attempt failed: ${latest.error}`, failed: false }
  const blockedReason = publication.enabled
    ? null
    : !github.can_publish_main
      ? MAIN_PUBLICATION_NOT_ALLOWED
      : !connection.public_confirmed
        ? MAIN_PUBLICATION_UNCONFIRMED
        : null
  return { enabled: publication.enabled, blockedReason, summary, attempt }
}
