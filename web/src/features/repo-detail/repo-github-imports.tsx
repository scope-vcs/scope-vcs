import type { RepoViews } from '@/api/repo-views'
import type { GitHubConnectionResponse, ViewId } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from '@/components/ui/dialog'
import { CiLedgerRow, CiPill } from './repo-ci-ledger'
import { RepoGitHubIssueImport } from './repo-github-issue-import'
import { githubImportsSummary } from './repo-github-imports-model'
import { RepoGitHubRunImport } from './repo-github-run-import'
import { useSettingsAction } from './use-settings-action'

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
          <DialogContent>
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
            <CiPill key={status.text} variant={status.tone === 'danger' ? 'danger' : 'neutral'}>{status.text}</CiPill>
          ))}
        </>
      )}
    />
  )
}
