import type { ViewDefinition, ViewId, Views, ZoneId } from './types.generated'

const IDENTIFIER = /^[a-z][a-z0-9_-]{0,31}$/

export type ZoneKind = 'anyone' | 'full' | 'custom'

export type RepoViews = {
  zones: readonly ZoneId[]
  definitions: readonly ViewDefinition[]
  full: ViewId | null
  anyone: ViewId | null
  get: (view: ViewId) => ViewDefinition | null
  name: (view: ViewId) => string
  zoneName: (zone: ZoneId) => string
  zoneKind: (zone: ZoneId) => ZoneKind
  mayRead: (reader: ViewId, target: ViewId) => boolean
  readableBy: (reader: ViewId) => ViewDefinition[]
  zonesOf: (view: ViewId) => readonly ZoneId[] | 'all'
}

export function parseViewId(value: unknown): ViewId {
  if (typeof value === 'string' && IDENTIFIER.test(value)) return value
  throw new Error(`Unsupported view: ${String(value)}`)
}

export function parseZoneId(value: unknown): ZoneId {
  if (typeof value === 'string' && IDENTIFIER.test(value)) return value
  throw new Error(`Unsupported zone: ${String(value)}`)
}

export function repoViews({ zones, views: definitions }: Views): RepoViews {
  const byId = new Map(definitions.map((definition) => [definition.id, definition]))
  const full = definitions.find((definition) => !Array.isArray(definition.zones))?.id ?? null
  const anyone = definitions.find((definition) => definition.readers === 'anyone')?.id ?? null

  const zonesOf = (view: ViewId): readonly ZoneId[] | 'all' => {
    const shown = byId.get(view)?.zones ?? []
    return Array.isArray(shown) ? shown : 'all'
  }
  const reads = (view: ViewId, zone: ZoneId) => {
    const shown = zonesOf(view)
    return shown === 'all' ? byId.has(view) && zones.includes(zone) : shown.includes(zone)
  }

  const mayRead = (reader: ViewId, target: ViewId) => {
    if (reader === target) return byId.has(reader)
    if (!byId.has(reader) || !byId.has(target) || target === full) return false
    if (reader === full || target === anyone) return true
    const readerZones = zonesOf(reader)
    const targetZones = zonesOf(target)
    if (readerZones === 'all' || targetZones === 'all') return false
    return targetZones.length > 0
      && targetZones.length < readerZones.length
      && targetZones.every((zone) => readerZones.includes(zone))
  }

  return {
    zones,
    definitions,
    full,
    anyone,
    get: (view) => byId.get(view) ?? null,
    name: (view) => byId.get(view)?.name ?? view,
    zoneName: (zone) => byId.get(zone)?.name ?? zone,
    zoneKind: (zone) => {
      if (anyone !== null && reads(anyone, zone)) return 'anyone'
      return definitions.every((definition) => definition.id === full || !reads(definition.id, zone))
        ? 'full'
        : 'custom'
    },
    mayRead,
    readableBy: (reader) => definitions.filter((definition) => mayRead(reader, definition.id)),
    zonesOf,
  }
}
