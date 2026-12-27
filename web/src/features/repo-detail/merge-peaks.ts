const weekColors = ['#9490ff', '#59adff', '#51e1bd', '#ffbe59', '#ff715e']
const centralDate = new Intl.DateTimeFormat('en-CA', { timeZone: 'America/Chicago' })

export function mergeRefreshWindow(latest: string | undefined, nowUnix: number) {
  if (!latest || latest >= centralDate.format(nowUnix * 1000)) return null
  return Math.floor(nowUnix / (5 * 60))
}

export function mergeLandscape(counts: Record<string, number>) {
  const dates = Object.keys(counts).sort()
  if (dates.length !== 35) return null
  const max = Math.max(1, ...Object.values(counts))
  const weeks = weekColors.map((color, week) => {
    const baseline = 146 + 49 * week
    const days = dates.slice(week * 7, week * 7 + 7).map((date, day) => {
      const count = counts[date] ?? 0
      const x = 49 + day * 97
      const y = baseline - Math.round(count * 138 / max)
      return { date, count, x, y }
    })
    const points = [{ x: -48, y: baseline }, ...days, { x: 728, y: baseline }]
    let curve = `M-48 ${baseline}`
    points.slice(1).forEach(({ x, y }, index) => {
      const previous = points[index]
      if (!previous) return
      curve += `C${previous.x + 42} ${previous.y} ${x - 42} ${y} ${x} ${y}`
    })
    return { color, days, curve, total: days.reduce((sum, day) => sum + day.count, 0) }
  })
  return weeks
}

export type MergeWeeks = NonNullable<ReturnType<typeof mergeLandscape>>

export function nearestDay(weeks: MergeWeeks, x: number, y: number) {
  const column = Math.max(0, Math.min(6, Math.floor(x * 7 / 680)))
  const days = weeks.flatMap(week => week.days.slice(column, column + 1))
  return days.reduce((best, day) => Math.abs(day.y - y) <= Math.abs(best.y - y) ? day : best).date
}
