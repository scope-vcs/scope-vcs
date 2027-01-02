export const FILE_PAGE_SIZE = 100

export function filePage<Row extends { path: string }>(rows: readonly Row[], query: string, offset: number) {
  const filter = query.trim().toLowerCase()
  const matches = filter ? rows.filter(row => row.path.toLowerCase().includes(filter)) : rows
  const start = offset < matches.length ? offset : 0
  const end = Math.min(start + FILE_PAGE_SIZE, matches.length)
  return { start, end, total: matches.length, rows: matches.slice(start, end) }
}
