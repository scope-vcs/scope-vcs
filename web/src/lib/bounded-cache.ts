export type BoundedCacheOptions<Value> = {
  maxEntries: number
  maxWeight?: number
  weightOf?: (value: Value) => number
}

type CacheEntry<Value> = {
  value: Value
  weight: number
}

export function createBoundedCache<Key, Value>({
  maxEntries,
  maxWeight = Number.POSITIVE_INFINITY,
  weightOf = () => 0,
}: BoundedCacheOptions<Value>) {
  if (!Number.isInteger(maxEntries) || maxEntries < 0) throw new RangeError(`maxEntries must be a non-negative integer, got ${maxEntries}`)
  if (Number.isNaN(maxWeight) || maxWeight < 0) throw new RangeError(`maxWeight must be a non-negative number, got ${maxWeight}`)
  const entries = new Map<Key, CacheEntry<Value>>()
  let totalWeight = 0

  const remove = (key: Key) => {
    const entry = entries.get(key)
    if (!entry) return false
    entries.delete(key)
    totalWeight -= entry.weight
    return true
  }

  return {
    clear() {
      entries.clear()
      totalWeight = 0
    },
    delete: remove,
    get(key: Key) {
      const entry = entries.get(key)
      if (!entry) return undefined
      entries.delete(key)
      entries.set(key, entry)
      return entry.value
    },
    peek(key: Key) {
      return entries.get(key)?.value
    },
    keys() {
      return [...entries.keys()]
    },
    set(key: Key, value: Value) {
      const weight = weightOf(value)
      if (!Number.isFinite(weight) || weight < 0) throw new RangeError(`weightOf must return a finite non-negative number, got ${weight}`)
      remove(key)
      if (maxEntries === 0 || weight > maxWeight) return
      entries.set(key, { value, weight })
      totalWeight += weight
      for (const [oldest, entry] of entries) {
        if (entries.size <= maxEntries && totalWeight <= maxWeight) break
        entries.delete(oldest)
        totalWeight -= entry.weight
      }
    },
    stats() {
      return { entries: entries.size, totalWeight }
    },
  }
}
