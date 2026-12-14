import type { RepoViews } from '@/api/repo-views'
import type {
  GitHubConnectionResponse,
  ViewId,
  GitHubIssueImportResponse,
} from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from '@/components/ui/dialog'
import { CiLedgerRow, CiStatus } from './repo-ci-ledger'
import { RepoGitHubRunImport } from './repo-github-run-import'
import { useSettingsAction, type SettingsAction } from './use-settings-action'
import { ViewSelect } from '@/components/view-select'
import { cn } from '@/lib/utils'
import { Download, LoaderCircle } from 'lucide-react'
import { useId, useState } from 'react'

export function RepoGitHubImports({
  connected,
  github,
  importIssuesInto,
  importRuns,
  saveRunCount,
  views,
}: {
  connected: boolean
  github: GitHubConnectionResponse
  importIssuesInto: (view: ViewId) => Promise<GitHubConnectionResponse>
  importRuns: () => Promise<unknown>
  saveRunCount: (count: number) => Promise<unknown>
  views: Pick<RepoViews, 'definitions' | 'name'>
}) {
  const runAction = useSettingsAction<'save' | 'import'>()
  const issueAction = useSettingsAction<'import'>()
  const summary = githubImportsSummary(github)
  const issueView = connected ? github.issue_import_default_view : null
  return (
    <CiLedgerRow
      action={(
        <Dialog>
          <DialogTrigger asChild>
            <Button size="sm" type="button" variant="secondary">Import</Button>
          </DialogTrigger>
          <DialogContent className="grid-cols-1 wrap-anywhere">
            <DialogHeader>
              <DialogTitle>GitHub imports</DialogTitle>
              <DialogDescription>
                Bring workflow runs and open issues from GitHub into Scope. Nothing is written to GitHub.
              </DialogDescription>
            </DialogHeader>
            <div className="divide-y divide-border">
              <RepoGitHubRunImport
                action={runAction}
                connected={connected}
                github={github}
                importNow={importRuns}
                key={github.run_import_count}
                saveCount={saveRunCount}
              />
              {issueView && (
                <RepoGitHubIssueImport
                  action={issueAction}
                  defaultView={issueView}
                  importInto={importIssuesInto}
                  issueImport={github.issue_import}
                  key={issueView}
                  views={views}
                />
              )}
            </div>
          </DialogContent>
        </Dialog>
      )}
      label="Imports"
      value={(
        <>
          <span>{summary.runs}</span>
          {summary.statuses.map((status) => (
            <CiStatus key={status.text} variant={status.tone === 'danger' ? 'danger' : 'neutral'}>{status.text}</CiStatus>
          ))}
        </>
      )}
    />
  )
}

type GitHubImportStatus = { text: string; tone: 'muted' | 'danger' }

function importStatus(
  job: { state: 'queued' | 'running' | 'succeeded' | 'failed'; error: string | null } | null,
  noun: { plural: string; singular: string; title: string },
): GitHubImportStatus | null {
  if (!job) return null
  if (job.state === 'queued' || job.state === 'running') {
    return { text: job.error ? `Retrying ${noun.singular} import` : `Importing ${noun.plural}`, tone: 'muted' }
  }
  return job.state === 'failed' ? { text: `${noun.title} import failed`, tone: 'danger' } : null
}

function githubImportsSummary(github: GitHubConnectionResponse) {
  const count = github.run_import_count
  const statuses = [
    importStatus(github.run_import, { plural: 'runs', singular: 'run', title: 'Run' }),
    importStatus(github.issue_import, { plural: 'issues', singular: 'issue', title: 'Issue' }),
  ].filter((status): status is GitHubImportStatus => status !== null)
  return { runs: count === 1 ? '1 recent run' : `${count} recent runs`, statuses }
}

function RepoGitHubIssueImport({
  action,
  defaultView,
  importInto,
  issueImport,
  views,
}: {
  action: SettingsAction<'import'>
  defaultView: ViewId
  importInto: (view: ViewId) => Promise<GitHubConnectionResponse>
  issueImport: GitHubIssueImportResponse | null
  views: Pick<RepoViews, 'definitions' | 'name'>
}) {
  const viewFieldId = useId()
  const [view, setView] = useState(defaultView)
  const { act, errorAlert, pending } = action
  const status = githubIssueImportView(issueImport, issueImport ? views.name(issueImport.view) : '')
  const working = pending !== null || status?.working === true

  return (
    <div className="space-y-2 py-4 first:pt-0 last:pb-0">
      <div>
        <div className="font-medium leading-5">Import open issues</div>
        <p className="leading-5 text-muted-foreground">
          Scope opens a request in the view you choose for each open issue on GitHub, with its
          comments. Issues that already have a request stay as they are. Nothing is written to
          GitHub.
        </p>
      </div>
      <form
        className="flex flex-wrap items-center gap-2"
        onSubmit={(event) => {
          event.preventDefault()
          if (!working) void act('import', 'The import could not start', () => importInto(view))
        }}
      >
        <label className="text-muted-foreground" htmlFor={viewFieldId}>View</label>
        <ViewSelect
          className="max-w-48"
          disabled={working}
          id={viewFieldId}
          onChange={setView}
          value={view}
          views={views.definitions}
        />
        <Button disabled={working} size="sm" type="submit" variant="secondary">
          {working ? <LoaderCircle className="size-3.5 animate-spin" /> : <Download className="size-3.5" />}
          <span>Import open issues</span>
        </Button>
      </form>
      {status && (
        <p aria-live="polite" className="break-words leading-5 text-muted-foreground">
          <span className={cn(status.failed && 'text-danger-strong')}>{status.status}</span>
          {status.read && ` ${status.read}`}
        </p>
      )}
      {errorAlert}
    </div>
  )
}

type GitHubIssueImportView = {
  working: boolean
  failed: boolean
  status: string
  read: string
}

function githubIssueImportView(
  issueImport: GitHubIssueImportResponse | null,
  viewName: string,
): GitHubIssueImportView | null {
  if (!issueImport) return null
  const error = issueImport.error?.trim().replace(/\.$/, '') ?? null
  const read = readSoFar(issueImport)
  switch (issueImport.state) {
    case 'queued':
    case 'running':
      if (error) {
        return {
          working: issueImport.state === 'running',
          failed: true,
          status: `Import failed: ${error}. Retrying.`,
          read,
        }
      }
      return {
        working: true,
        failed: false,
        status: issueImport.state === 'queued'
          ? `Waiting to import open issues into the ${viewName} view.`
          : `Importing open issues into the ${viewName} view.`,
        read,
      }
    case 'succeeded':
      return {
        working: false,
        failed: false,
        status: read
          ? `Import into the ${viewName} view finished.`
          : 'GitHub had no open issues to import.',
        read,
      }
    case 'failed':
      return {
        working: false,
        failed: true,
        status: `Import failed: ${error ?? 'GitHub did not answer'}.`,
        read,
      }
  }
}

function readSoFar(issueImport: GitHubIssueImportResponse) {
  return [
    issueImport.imported_count > 0 && `${issues(issueImport.imported_count)} imported.`,
    issueImport.already_imported_count > 0
      && `${issues(issueImport.already_imported_count)} already had a request.`,
    issueImport.skipped_count > 0 && `${issues(issueImport.skipped_count)} could not be imported.`,
  ].filter(Boolean).join(' ')
}

function issues(count: number) {
  return count === 1 ? '1 issue' : `${count} issues`
}
