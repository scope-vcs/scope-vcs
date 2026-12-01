import type {
  GitHubAuthorizeResponse,
  GitHubChecksResponse,
  GitHubConnectionResponse,
  GitHubConnectionTestResponse,
  GitHubConnectionTestResultResponse,
  GitHubReviewBotRequest,
  ViewId,
} from '@/api/types.generated'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { TextSkeleton } from '@/components/ui/text-skeleton'
import type { CachedResource } from '@/lib/use-cached-resource'
import { cn } from '@/lib/utils'
import { LoaderCircle, Plug } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { openGitHubAuthorization } from '../github/github-authorization'
import { CiStrip } from './repo-ci-ledger'
import {
  githubConnectionView,
  githubVisibilityView,
  githubWithheldRequestsText,
} from './repo-github-connection-model'
import { RepoGitHubConnectionTestResults } from './repo-github-connection-test'
import { RepoGitHubImports } from './repo-github-imports'
import { RepoGitHubMainPublication } from './repo-github-main-publication'
import { RepoGitHubWorkflows } from './repo-github-workflows'
import { useRepoViews } from './repo-layout-context'
import { RepoRequiredChecks } from './repo-required-checks'
import { RepoReviewBots } from './repo-review-bots'
import { CiSection } from './repo-settings-sections'
import { useSettingsAction } from './use-settings-action'

export function RepoCiSection({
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
}: {
  checks: CachedResource<GitHubChecksResponse>
  confirmPublic: () => Promise<GitHubConnectionResponse>
  disconnect: () => Promise<GitHubConnectionResponse>
  github: GitHubConnectionResponse | null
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
}) {
  const { act, errorAlert, pending } = useSettingsAction<'connect' | 'disconnect' | 'confirm' | 'test'>()
  const [testRun, setTestRun] = useState<{
    key: string
    results: GitHubConnectionTestResultResponse[]
  } | null>(null)
  const views = useRepoViews()
  const connectionKey = github?.connection && !github.connection.disconnected
    ? `${github.connection.github_full_name}:${github.connection.connected_at_unix}`
    : null
  const testResults = connectionKey && testRun?.key === connectionKey ? testRun.results : null
  const connect = () =>
    act('connect', 'GitHub could not be opened', () => openGitHubAuthorization(startAuthorization), true)
  const runTest = () => act('test', 'The connection could not be tested', async () => {
    const { results } = await testConnection()
    if (connectionKey) setTestRun({ key: connectionKey, results })
  })

  if (!github) {
    return (
      <CiSection>
        <TextSkeleton length="long" />
      </CiSection>
    )
  }

  const view = githubConnectionView(github)
  const visibility = githubVisibilityView(github)
  const spinner = <LoaderCircle className="size-3.5 animate-spin" />
  const connectButton = (label: string) => (
    <Button disabled={pending !== null} onClick={() => void connect()} size="sm" type="button">
      {pending === 'connect' ? spinner : <Plug className="size-3.5" />}
      <span>{label}</span>
    </Button>
  )
  const repositoryLink = (name: string, url: string) => (
    <a className="min-w-0 truncate font-semibold text-foreground underline-offset-4 hover:underline" href={url} rel="noreferrer" target="_blank">
      {name}
    </a>
  )
  const linked = view.kind === 'connected' || view.kind === 'disconnected'

  return (
    <CiSection>
      <div className="overflow-hidden rounded-lg border border-border bg-card text-sm">
        {view.kind === 'unconfigured' && (
          <CiHeader dot="muted">
            <span className="text-muted-foreground">GitHub is not configured on this server.</span>
          </CiHeader>
        )}

        {view.kind === 'not_connected' && (
          <CiHeader actions={connectButton('Connect GitHub')} dot="muted">
            <span className="text-muted-foreground">Not connected to GitHub.</span>
          </CiHeader>
        )}

        {view.kind === 'connected' && (
          <CiHeader
            actions={(
              <>
                <Button
                  aria-label="Test connection"
                  disabled={pending !== null}
                  onClick={() => void runTest()}
                  size="sm"
                  type="button"
                  variant="secondary"
                >
                  {pending === 'test' && spinner}
                  <span>Test</span>
                </Button>
                <Button
                  disabled={pending !== null}
                  onClick={() => void act('disconnect', 'Disconnect failed', disconnect)}
                  size="sm"
                  type="button"
                  variant="secondary"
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
            {visibility?.kind === 'public' && (
              <Badge title="Everything Scope pushes here is public." variant="neutral">Public</Badge>
            )}
            {view.handle && <span className="text-[13px] text-muted-foreground" title={view.detail}>@{view.handle}</span>}
          </CiHeader>
        )}

        {view.kind === 'disconnected' && (
          <CiHeader actions={connectButton('Reconnect')} dot="warning">
            <span className="sr-only">Disconnected from</span>
            {repositoryLink(view.name, view.url)}
            <Badge variant="warning">Disconnected</Badge>
            <span className="basis-full text-[13px] leading-5 text-muted-foreground">{view.reason}</span>
          </CiHeader>
        )}

        {visibility?.kind === 'unconfirmed' && (
          <CiStrip className="border-warning-border bg-warning-soft">
            <p className="min-w-0 flex-1 text-[13px] leading-5 text-warning-strong" role="note">
              This GitHub repository became public, so Scope stopped sending {githubWithheldRequestsText(views)} there.
              {visibility.canConfirm
                ? ' Allowing them makes their changes and the files they show public on GitHub.'
                : ' A maintainer who can change file visibility can allow them.'}
            </p>
            {visibility.canConfirm && (
              <Button
                disabled={pending !== null}
                onClick={() => void act('confirm', 'Confirmation failed', confirmPublic)}
                size="sm"
                type="button"
                variant="secondary"
              >
                {pending === 'confirm' && spinner}
                <span>Allow these requests</span>
              </Button>
            )}
          </CiStrip>
        )}

        {view.kind === 'connected' && testResults && (
          <RepoGitHubConnectionTestResults onDismiss={() => setTestRun(null)} results={testResults} />
        )}

        {errorAlert && <div className="border-b border-border px-4 py-2.5 last:border-b-0">{errorAlert}</div>}

        {view.kind === 'connected' && (
          <RepoGitHubMainPublication github={github} setEnabled={setMainPublication} />
        )}

        {view.kind === 'connected' && <RepoGitHubWorkflows checks={checks} repositoryUrl={view.url} />}

        {linked && <RepoRequiredChecks checks={checks.value} github={github} save={setRequiredChecks} />}

        {view.kind === 'connected' && (
          <RepoReviewBots
            github={github}
            saveBots={setReviewBots}
            saveComment={setReviewRequestComment}
            setPullRequests={setReviewBotPullRequests}
          />
        )}

        {linked && (
          <RepoGitHubImports
            connected={view.kind === 'connected'}
            github={github}
            importIssuesInto={startIssueImport}
            importRuns={startRunImport}
            saveRunCount={setRunImportCount}
            views={views}
          />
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
    <div className="flex flex-wrap items-center justify-between gap-2.5 border-b border-border bg-background px-4 py-2.5 last:border-b-0">
      <div className="flex min-w-0 flex-[1_1_10rem] flex-wrap items-center gap-2 leading-5">
        <span aria-hidden="true" className={cn('size-[7px] shrink-0 rounded-full', DOT_TONE[dot])} />
        {children}
      </div>
      {actions && <div className="flex items-center gap-1.5">{actions}</div>}
    </div>
  )
}
