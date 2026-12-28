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
import { CiLedgerRow, CiStatus } from './repo-ci-ledger'
import { GITHUB_CHECKS_INCOMPLETE, githubCheckStatus, type GitHubCheckStatus } from './repo-github-checks-model'

export function RepoRequiredChecks({
  checks,
  github,
  save,
}: {
  checks: GitHubChecksResponse | null
  github: GitHubConnectionResponse
  save: (names: string[]) => Promise<GitHubConnectionResponse>
}) {
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const summary = requiredChecksSummary(github.required_checks, checks)

  async function saveRequirements(names: string[]) {
    setError(null)
    setPending(true)
    try {
      return await save(names)
    } catch (cause) {
      setError(resourceErrorMessage(cause, 'Try again.'))
      return null
    } finally {
      setPending(false)
    }
  }

  return (
    <CiLedgerRow
      action={(
        <Dialog>
          <DialogTrigger asChild>
            <Button size="sm" type="button" variant="secondary">Edit</Button>
          </DialogTrigger>
          <DialogContent className="grid-cols-1 wrap-anywhere">
            <RequiredChecksEditor
              checks={checks}
              clearError={() => setError(null)}
              error={error}
              pending={pending}
              save={saveRequirements}
              saved={github.required_checks}
            />
          </DialogContent>
        </Dialog>
      )}
      label="Required checks"
      value={summary.first === null ? 'None' : (
        <>
          <span
            className="max-w-full font-mono text-xs leading-5 text-foreground"
            title={summary.first}
          >
            {summary.first}
          </span>
          {summary.more > 0 && <CiStatus className="font-mono">+{summary.more}</CiStatus>}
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
  clearError,
  error,
  pending,
  save,
  saved,
}: {
  checks: GitHubChecksResponse | null
  clearError: () => void
  error: string | null
  pending: boolean
  save: (names: string[]) => Promise<GitHubConnectionResponse | null>
  saved: string[]
}) {
  const [selection, setSelection] = useState<RequiredChecksSelection>({ source: saved, names: saved, conflict: false })
  const [query, setQuery] = useState('')
  const [filter, setFilter] = useState<RequiredChecksFilter>('all')
  const [draft, setDraft] = useState('')
  const [justSaved, setJustSaved] = useState<string[] | null>(null)
  const followed = followSavedRequirements(selection, saved)
  if (followed !== selection) setSelection(followed)
  const dirty = !sameCheckNames(selection.names, selection.source)
  const { rows, total } = requiredCheckRows(checks, selection, query, filter)
  const name = draft.trim()
  const canAdd = name.length > 0 && !selection.names.includes(name) && !pending

  function select(next: string[]) {
    setSelection((current) => ({ ...current, names: next }))
    clearError()
    setJustSaved(null)
  }

  async function update() {
    const result = await save(selection.names)
    if (!result) return
    setSelection({ source: result.required_checks, names: result.required_checks, conflict: false })
    setJustSaved(result.required_checks)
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
            className="max-h-64 overflow-y-auto overscroll-contain"
          >
            {rows.map((row) => (
              <li key={row.name}>
                <label className="flex min-h-11 cursor-pointer flex-wrap items-center gap-x-3 gap-y-0.5 px-3 py-2 hover:bg-muted/50">
                  <input
                    checked={row.selected}
                    className="size-4 shrink-0 accent-success"
                    disabled={pending}
                    onChange={(event) => select(event.target.checked
                      ? [...selection.names, row.name]
                      : selection.names.filter((existing) => existing !== row.name))}
                    type="checkbox"
                  />
                  <span className="min-w-32 flex-1 break-words font-mono text-xs [overflow-wrap:anywhere]">{row.name}</span>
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
          <p className="py-2.5 leading-5 text-muted-foreground">
            {total > 0
              ? 'No results match.'
              : checks?.incomplete
                ? 'No results listed. Enter an exact name.'
                : checks
                ? 'No results found. Add a workflow that runs on Scope requests, or enter an exact name.'
                : 'No results selected.'}
          </p>
        )}
        {checks?.incomplete && (
          <p className="leading-5 text-warning-strong">
            {GITHUB_CHECKS_INCOMPLETE}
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
            className="h-8 min-w-0 font-mono"
            disabled={pending}
            onChange={(event) => setDraft(event.target.value)}
            placeholder="Result name"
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
            clearError()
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

type RequiredChecksFilter = 'all' | 'selected'

type RequiredChecksSelection = { source: string[]; names: string[]; conflict: boolean }

type RequiredCheckRow = { name: string; selected: boolean; status: GitHubCheckStatus | null }

function sameCheckNames(left: string[], right: string[]) {
  return left.length === right.length && left.every((name) => right.includes(name))
}

function followSavedRequirements(
  selection: RequiredChecksSelection,
  saved: string[],
): RequiredChecksSelection {
  if (sameCheckNames(selection.source, saved)) return selection
  const edited = !sameCheckNames(selection.source, selection.names)
  return {
    source: saved,
    names: edited ? selection.names : saved,
    conflict: edited && !sameCheckNames(selection.names, saved),
  }
}

function requiredCheckRows(
  checks: GitHubChecksResponse | null,
  selection: RequiredChecksSelection,
  query: string,
  filter: RequiredChecksFilter,
): { rows: RequiredCheckRow[]; total: number } {
  const catalog = new Map((checks?.checks ?? []).map((check) => [check.name, check]))
  const candidates = [...new Set([...catalog.keys(), ...selection.source, ...selection.names])]
  const needle = query.trim().toLowerCase()
  const rows = candidates
    .filter((name) => filter === 'all' || selection.names.includes(name))
    .filter((name) => name.toLowerCase().includes(needle))
    .map((name) => ({
      name,
      selected: selection.names.includes(name),
      status: checks ? githubCheckStatus(catalog.get(name), checks.incomplete === true) : null,
    }))
  return { rows, total: candidates.length }
}

function requiredChecksStatus(selection: RequiredChecksSelection, justSaved: string[] | null) {
  const dirty = !sameCheckNames(selection.names, selection.source)
  if (justSaved && sameCheckNames(justSaved, selection.source) && !dirty) return 'Requirements saved for future pushes.'
  const count = selection.names.length
  return `${count} ${count === 1 ? 'result' : 'results'} selected${dirty ? ' · unsaved changes' : ''}`
}

function requiredChecksSummary(saved: string[], checks: GitHubChecksResponse | null) {
  const catalog = new Map((checks?.checks ?? []).map((check) => [check.name, check]))
  return {
    first: saved[0] ?? null,
    more: Math.max(0, saved.length - 1),
    warning: checks !== null && saved.some((name) => githubCheckStatus(catalog.get(name), checks.incomplete === true).tone === 'warning'),
  }
}
