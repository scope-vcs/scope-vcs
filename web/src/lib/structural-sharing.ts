export function replaceEqualDeep<T>(previous: unknown, next: T): T {
  if (previous === next) return next
  if (Array.isArray(previous) && Array.isArray(next)) {
    let equal = previous.length === next.length
    const shared = next.map((item: unknown, index) => {
      const value = replaceEqualDeep(previous[index], item)
      if (value !== previous[index]) equal = false
      return value
    })
    return (equal ? previous : shared) as T
  }
  if (!isPlainObject(previous) || !isPlainObject(next)) return next
  const previousKeys = Object.keys(previous)
  const nextKeys = Object.keys(next)
  let equal = previousKeys.length === nextKeys.length
  const shared: Record<string, unknown> = {}
  for (const key of nextKeys) {
    const value = replaceEqualDeep(previous[key], next[key])
    if (value !== previous[key] || !Object.hasOwn(previous, key)) equal = false
    shared[key] = value
  }
  return (equal ? previous : shared) as T
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  if (typeof value !== 'object' || value === null) return false
  const prototype = Object.getPrototypeOf(value) as unknown
  return prototype === Object.prototype || prototype === null
}

export function deepEqual(left: unknown, right: unknown): boolean {
  if (Object.is(left, right)) return true
  if (Array.isArray(left) && Array.isArray(right)) {
    return left.length === right.length && left.every((item, index) => deepEqual(item, right[index]))
  }
  if (!isPlainObject(left) || !isPlainObject(right)) return false
  const keys = Object.keys(left)
  return keys.length === Object.keys(right).length &&
    keys.every((key) => Object.hasOwn(right, key) && deepEqual(left[key], right[key]))
}
