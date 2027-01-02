import type { RepoViews } from '../../api/repo-views'
import type { RepoListedFile } from '../../api/types'
import type { RepoConfigFiles, VisibilityPreview } from '../../api/types.generated'

export type Assignments = Map<string, string>

export function starterZones(views: RepoViews, fallback: string): [string, ...string[]] | null {
  const open = views.zones.filter(zone => views.zoneKind(zone) === 'anyone')
  const team = views.zones.filter(zone => views.zoneKind(zone) === 'custom')
  if (!open[0] || open.length !== 1 || team.length > 1 || views.zoneKind(fallback) !== 'full'
    || views.zones.length !== team.length + 2 || views.definitions.length !== views.zones.length) return null
  return [open[0], ...team, fallback]
}

export function zoneOf(paths: Assignments, path: string, fallback: string) {
  for (let slash = path.indexOf('/', 1); slash !== -1; slash = path.indexOf('/', slash + 1)) {
    const folder = paths.get(path.slice(0, slash) + '/**')
    if (folder) return folder
  }
  return paths.get(path) ?? fallback
}

export function assignZone(paths: Assignments, path: string, zone: string, fallback: string, files: RepoListedFile[]) {
  const next = new Map(paths)
  const prefix = path.endsWith('/**') ? path.slice(0, -2) : null
  for (const [rule, previous] of paths) {
    if (rule === path || (prefix && rule.startsWith(prefix))) next.delete(rule)
    else if (rule.endsWith('/**') && path.startsWith(rule.slice(0, -2))) {
      next.delete(rule)
      for (const file of files) {
        if (file.path.startsWith(rule.slice(0, -2)) && file.path !== path && !file.path.startsWith(prefix ?? path + '/')) next.set(file.path, previous)
      }
    }
  }
  if (zone !== fallback) next.set(path, zone)
  return next
}

export function setupOrder(a: string, b: string) {
  return Number(a.startsWith('/.')) - Number(b.startsWith('/.'))
}

export function importChoices(roots: string[]) {
  return roots.filter(path => /^\/[^/*\\\p{Cc}\p{Cf}]+(?:\/\*\*)?$/u.test(path) && !/^\/\.scope(?:\/|$)/i.test(path))
    .sort((a, b) => Number(b.endsWith('/**')) - Number(a.endsWith('/**')) || setupOrder(a, b) || a.localeCompare(b))
}

export function matchingChoices(draft: Assignments, files: RepoConfigFiles, valid: Set<string>, zones: string[]) {
  if (files.rules.length || files.default !== zones.at(-1)) return new Map<string, string>()
  return new Map([...draft].filter(([path, zone]) => valid.has(path) && zones.includes(zone) && zone !== files.default))
}

export function selectablePaths(files: RepoListedFile[]) {
  const valid = new Set<string>()
  for (const { path } of files) {
    if (!path.startsWith('/') || /^\/\.scope(?:\/|$)/i.test(path) || /[*\\\p{Cc}\p{Cf}]/u.test(path)) continue
    valid.add(path)
    for (let slash = path.indexOf('/', 1); slash !== -1; slash = path.indexOf('/', slash + 1)) {
      valid.add(path.slice(0, slash) + '/**')
    }
  }
  return valid
}

export function simpleRules(files: RepoConfigFiles, valid: Set<string>, zones: readonly string[]) {
  const paths: Assignments = new Map()
  for (const { path, zone } of files.rules) {
    if (zone === files.default || !zones.includes(zone) || !valid.has(path) || paths.has(path)) return null
    paths.set(path, zone)
  }
  for (const path of paths.keys()) {
    if (zoneOf(paths, path, '') !== paths.get(path)) return null
  }
  return paths
}

export function filesInView(files: RepoListedFile[], views: RepoViews, view: string) {
  const zones = views.zonesOf(view)
  return zones === 'all' ? files : files.filter(file => zones.includes(file.label))
}

export function previewMatches(preview: VisibilityPreview, files: RepoListedFile[], selected: RepoListedFile[]) {
  const actual = new Map(files.map(file => [file.path, file.label]))
  for (const change of preview.changes) {
    if (change.history_only) continue
    if (actual.get(change.path) !== change.before_zone) return false
    actual.set(change.path, change.after_zone)
  }
  return actual.size === selected.length && selected.every(file => actual.get(file.path) === file.label)
}
