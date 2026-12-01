import type { RepoViews } from '@/api/repo-views'
import type { GitHubConnectionResponse, GitHubIssueImportResponse, ViewId } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { ViewSelect } from '@/components/view-select'
import { cn } from '@/lib/utils'
import { Download, LoaderCircle } from 'lucide-react'
import { useId, useState } from 'react'
import { githubIssueImportView } from './repo-github-issue-import-model'
import type { SettingsAction } from './use-settings-action'

export function RepoGitHubIssueImport({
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
        <div aria-live="polite" className="break-words leading-5 text-muted-foreground">
          <p>
            <span className={cn(status.failed && 'text-danger-strong')}>{status.status}</span>
            {status.read && ` ${status.read}`}
          </p>
          {status.skipped.length > 0 && (
            <ul className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-2">
              {status.skipped.map(({ issue, reason }) => (
                <li className="col-span-2 grid grid-cols-subgrid" key={issue}>
                  <span className="tabular-nums text-foreground">{issue}</span>
                  <span>{reason}</span>
                </li>
              ))}
              {status.unlistedSkipped > 0 && (
                <li className="col-span-2">{status.unlistedSkipped} more are not listed.</li>
              )}
            </ul>
          )}
        </div>
      )}
      {errorAlert}
    </div>
  )
}
