import type {
  HistoryVisibilityChangeResponse,
  ViewDefinition,
  ViewsTransition,
} from '../../api/types.generated'

export function viewsTransitionChanges({ before, after }: ViewsTransition): string[] {
  const previous = new Map(before.views.map((view) => [view.id, view]))
  const next = new Map(after.views.map((view) => [view.id, view]))
  const name = (id: string) => next.get(id)?.name ?? previous.get(id)?.name ?? id
  const names = (ids: readonly string[]) => ids.map(name).join(', ')
  const changes: string[] = []

  for (const zone of after.zones) {
    if (!before.zones.includes(zone)) changes.push(`Added label ${name(zone)}`)
  }
  for (const view of after.views) {
    const old = previous.get(view.id)
    if (!old) {
      changes.push(addedView(view, names))
      continue
    }
    if (old.name !== view.name) changes.push(`Renamed ${old.name} to ${view.name}`)
    const oldZones = shownZones(old)
    const newZones = shownZones(view)
    if (oldZones !== 'all' && newZones !== 'all') {
      const gained = newZones.filter((id) => !oldZones.includes(id))
      const lost = oldZones.filter((id) => !newZones.includes(id))
      if (gained.length > 0) changes.push(`${view.name} now shows ${names(gained)}`)
      if (lost.length > 0) changes.push(`${view.name} no longer shows ${names(lost)}`)
    }
    if (old.readers !== view.readers) {
      changes.push(view.readers === 'anyone'
        ? `${view.name} is now readable by anyone`
        : `${view.name} is now readable only by assigned members`)
    }
  }
  for (const view of before.views) {
    if (!next.has(view.id)) changes.push(`Removed ${view.name}`)
  }
  for (const zone of before.zones) {
    if (!after.zones.includes(zone)) changes.push(`Removed label ${name(zone)}`)
  }
  return changes
}

export function transitionPathLabel(change: HistoryVisibilityChangeResponse, viewName: string) {
  if (change.old_label !== change.new_label) return null
  return change.file?.kind === 'Deleted' ? `Left ${viewName}` : `Entered ${viewName}`
}

function addedView(view: ViewDefinition, names: (ids: readonly string[]) => string) {
  const zones = shownZones(view)
  if (zones === 'all') return `Added ${view.name}, showing every file`
  return zones.length > 0 ? `Added ${view.name}, showing ${names(zones)}` : `Added ${view.name}`
}

function shownZones(view: ViewDefinition): readonly string[] | 'all' {
  return Array.isArray(view.zones) ? view.zones : 'all'
}
