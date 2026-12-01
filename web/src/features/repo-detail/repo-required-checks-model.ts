import type { GitHubChecksResponse } from '../../api/types.generated'
import { githubCheckStatus, type GitHubCheckStatus } from './repo-github-checks-model'

export type RequiredChecksFilter = 'all' | 'selected'

export type RequiredChecksSelection = { source: string[]; names: string[]; conflict: boolean }

type RequiredCheckRow = { name: string; selected: boolean; status: GitHubCheckStatus | null }

export function sameCheckNames(left: string[], right: string[]) {
  return left.length === right.length && left.every((name) => right.includes(name))
}

export function followSavedRequirements(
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

export function requiredCheckRows(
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
      status: checks ? githubCheckStatus(catalog.get(name)) : null,
    }))
  return { rows, total: candidates.length }
}

export function requiredChecksStatus(selection: RequiredChecksSelection, justSaved: string[] | null) {
  const dirty = !sameCheckNames(selection.names, selection.source)
  if (justSaved && sameCheckNames(justSaved, selection.source) && !dirty) return 'Requirements saved for future pushes.'
  const count = selection.names.length
  return `${count} ${count === 1 ? 'result' : 'results'} selected${dirty ? ' · unsaved changes' : ''}`
}

export function requiredChecksSummary(saved: string[], checks: GitHubChecksResponse | null) {
  const catalog = new Map((checks?.checks ?? []).map((check) => [check.name, check]))
  return {
    first: saved[0] ?? null,
    more: Math.max(0, saved.length - 1),
    warning: checks !== null && saved.some((name) => githubCheckStatus(catalog.get(name)).tone === 'warning'),
  }
}
