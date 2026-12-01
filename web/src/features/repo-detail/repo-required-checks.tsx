import type { GitHubChecksResponse, GitHubConnectionResponse } from '@/api/types.generated'
import { NavigationSearch } from '@/components/navigation-search'
import { PageErrorAlert } from '@/components/page-error-alert'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { resourceErrorMessage } from '@/lib/use-cached-resource'
import { Plus, TriangleAlert } from 'lucide-react'
import { useState } from 'react'
import { CiLedgerRow, CiPill } from './repo-ci-ledger'
import {
  followSavedRequirements,
  requiredCheckRows,
  requiredChecksStatus,
  requiredChecksSummary,
  sameCheckNames,
  type RequiredChecksFilter,
  type RequiredChecksSelection,
} from './repo-required-checks-model'

export function RepoRequiredChecks({
  checks,
  github,
  save,
}: {
  checks: GitHubChecksResponse | null
  github: GitHubConnectionResponse
  save: (names: string[]) => Promise<GitHubConnectionResponse>
}) {
  const summary = requiredChecksSummary(github.required_checks, checks)
  return (
    <CiLedgerRow
      action={(
        <Dialog>
          <DialogTrigger asChild>
            <Button size="sm" type="button" variant="secondary">Edit</Button>
          </DialogTrigger>
          <DialogContent>
            <RequiredChecksEditor checks={checks} save={save} saved={github.required_checks} />
          </DialogContent>
        </Dialog>
      )}
      label="Required checks"
      value={summary.first === null ? 'None' : (
        <>
          <span
            className="inline-block max-w-full truncate rounded border border-border bg-background px-1.5 font-mono text-xs leading-5 text-secondary-foreground sm:max-w-60"
            title={summary.first}
          >
            {summary.first}
          </span>
          {summary.more > 0 && <CiPill className="font-mono">+{summary.more}</CiPill>}
          {summary.warning && (
            <TriangleAlert
              aria-label="A required result may not report on requests"
              className="size-3.5 shrink-0 text-warning"
              role="img"
            />
          )}
        </>
      )}
    />
  )
}

function RequiredChecksEditor({
  checks,
  save,
  saved,
}: {
  checks: GitHubChecksResponse | null
  save: (names: string[]) => Promise<GitHubConnectionResponse>
  saved: string[]
}) {
  const [selection, setSelection] = useState<RequiredChecksSelection>({ source: saved, names: saved, conflict: false })
  const [query, setQuery] = useState('')
  const [filter, setFilter] = useState<RequiredChecksFilter>('all')
  const [draft, setDraft] = useState('')
  const [pending, setPending] = useState(false)
  const [justSaved, setJustSaved] = useState<string[] | null>(null)
  const [error, setError] = useState<string | null>(null)
  const followed = followSavedRequirements(selection, saved)
  if (followed !== selection) setSelection(followed)
  const dirty = !sameCheckNames(selection.names, selection.source)
  const { rows, total } = requiredCheckRows(checks, selection, query, filter)
  const name = draft.trim()
  const canAdd = name.length > 0 && !selection.names.includes(name) && !pending

  function select(next: string[]) {
    setSelection((current) => ({ ...current, names: next }))
    setError(null)
    setJustSaved(null)
  }

  async function update() {
    setError(null)
    setPending(true)
    try {
      const result = await save(selection.names)
      setSelection({ source: result.required_checks, names: result.required_checks, conflict: false })
      setJustSaved(result.required_checks)
    } catch (cause) {
      setError(resourceErrorMessage(cause, 'Try again.'))
    } finally {
      setPending(false)
    }
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle>Required checks</DialogTitle>
        <DialogDescription>
          Select the GitHub results a request must pass before it merges. Saved requirements apply to
          future pushes. Existing revisions keep their recorded requirements.
        </DialogDescription>
      </DialogHeader>
      <div className="grid gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <div className="flex min-w-40 flex-1">
            <NavigationSearch
              clearLabel="Clear check filter"
              label="Filter checks"
              onChange={setQuery}
              placeholder="Filter checks"
              shortcut={false}
              value={query}
            />
          </div>
          <ToggleGroup
            aria-label="Show checks"
            onValueChange={(value) => {
              if (value === 'all' || value === 'selected') setFilter(value)
            }}
            type="single"
            value={filter}
          >
            <ToggleGroupItem className="h-7" value="all">All</ToggleGroupItem>
            <ToggleGroupItem className="h-7" value="selected">Selected</ToggleGroupItem>
          </ToggleGroup>
        </div>
        {rows.length > 0 ? (
          <ul
            aria-label="Results required before merge"
            className="max-h-64 divide-y divide-border overflow-y-auto overscroll-contain rounded-lg border border-border bg-background"
          >
            {rows.map((row) => (
              <li key={row.name}>
                <label className="flex min-h-11 cursor-pointer flex-wrap items-center gap-x-3 gap-y-0.5 px-3 py-2 hover:bg-muted/50">
                  <input
                    checked={row.selected}
                    className="size-4 shrink-0 accent-primary"
                    disabled={pending}
                    onChange={(event) => select(event.target.checked
                      ? [...selection.names, row.name]
                      : selection.names.filter((existing) => existing !== row.name))}
                    type="checkbox"
                  />
                  <span className="min-w-32 flex-1 break-words font-mono text-[13px] [overflow-wrap:anywhere]">{row.name}</span>
                  {row.status && (
                    <span className={row.status.tone === 'warning' ? 'text-xs text-warning-strong' : 'text-xs text-muted-foreground'}>
                      {row.status.text}
                    </span>
                  )}
                </label>
              </li>
            ))}
          </ul>
        ) : (
          <p className="rounded-lg border border-border bg-background px-3 py-2.5 leading-5 text-muted-foreground">
            {total > 0
              ? 'No results match.'
              : checks
                ? 'No results found. Add a workflow that runs on Scope requests, or enter an exact name.'
                : 'No results selected.'}
          </p>
        )}
        <form
          className="flex gap-2"
          onSubmit={(event) => {
            event.preventDefault()
            if (!canAdd) return
            select([...selection.names, name])
            setDraft('')
          }}
        >
          <Input
            aria-label="Exact result name"
            className="h-8 min-w-0 font-mono text-[13px] md:text-[13px]"
            disabled={pending}
            onChange={(event) => setDraft(event.target.value)}
            placeholder="Exact result name, like ci / test"
            value={draft}
          />
          <Button disabled={!canAdd} size="sm" type="submit" variant="secondary">
            <Plus className="size-3.5" />
            <span>Add</span>
          </Button>
        </form>
      </div>
      {selection.conflict && (
        <p className="leading-5 text-muted-foreground" role="status">
          Requirements changed while you were editing. Your selection is preserved.
          {' '}<button className="underline" disabled={pending} onClick={() => {
            setSelection({ source: saved, names: saved, conflict: false })
            setJustSaved(null)
            setError(null)
          }} type="button">Use saved requirements</button>
        </p>
      )}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <p aria-live="polite" className="leading-5 text-muted-foreground">
          {requiredChecksStatus(selection, justSaved)}
        </p>
        <Button disabled={!dirty || pending} onClick={() => void update()} size="sm" type="button">
          {pending ? 'Saving…' : 'Save requirements'}
        </Button>
      </div>
      {error && (
        <PageErrorAlert className="mt-0" title="Requirements were not saved">
          {error}
        </PageErrorAlert>
      )}
    </>
  )
}
