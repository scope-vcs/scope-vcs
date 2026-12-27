import type { ReadableRepoSummary, RepoParams } from '@/api/types'
import { requestMergeabilityLabel } from '@/features/requests/detail/request-labels'
import { useUnixClock } from '@/lib/use-unix-clock'
import { Link } from '@tanstack/react-router'
import { useEffect, useEffectEvent, useId, useMemo, useState } from 'react'
import { Retry, useHomeQueue } from './home-components'
import { mergeLandscape, mergeRefreshWindow, nearestDay, type MergeWeeks } from './merge-peaks'
import './peaks-home.css'

const monthDay = new Intl.DateTimeFormat('en-US', { month: 'short', day: 'numeric', timeZone: 'UTC' })
const weekday = new Intl.DateTimeFormat('en-US', { weekday: 'short', timeZone: 'UTC' })
const contours = Array.from({ length: 25 }, (_, i) => 7 * (i + 1))

type Props = { repo: ReadableRepoSummary; params: RepoParams }

export function PeaksHome({ counts, params, repo, refresh }: Props & {
  counts: Record<string, number>
  refresh: () => void
}) {
  const weeks = useMemo(() => mergeLandscape(counts), [counts])
  const refreshWindow = mergeRefreshWindow(weeks?.at(-1)?.days.at(-1)?.date, useUnixClock())
  const refreshDay = useEffectEvent(refresh)
  useEffect(() => {
    if (refreshWindow !== null) refreshDay()
  }, [refreshWindow])
  return (
    <section aria-label="Merge activity" className="peaks-home">
      {weeks ? <Landscape weeks={weeks} /> : <Retry message="Merge counts unavailable." retry={refresh} />}
      <footer><ReviewNext params={params} repo={repo} /></footer>
    </section>
  )
}

function Landscape({ weeks }: { weeks: MergeWeeks }) {
  const [date, select] = useState<string | null>(null)
  const id = useId()
  const days = weeks.flatMap(week => week.days)
  const start = days[0]
  const end = days.at(-1)
  const selected = days.find(day => day.date === date) ?? end
  if (!start || !end || !selected) return null
  const index = days.indexOf(selected)
  const currentWeek = Math.floor(index / 7)
  const current = weeks[currentWeek]
  if (!current) return null
  const top = Math.min(...days.map(day => day.y)) - 32
  const height = 385 - top
  return (
    <>
      <header aria-live="polite">
        <div><strong>{selected.count}</strong> {selected.count === 1 ? 'merge' : 'merges'}</div>
        <div>
          <time dateTime={selected.date}>{weekday.format(Date.parse(selected.date))}, {monthDay.format(Date.parse(selected.date))}</time>
          <div>main · Central time</div>
        </div>
      </header>
      <div className="peaks-chart">
        <svg aria-hidden="true" viewBox={`0 ${top} 680 ${height}`} preserveAspectRatio="none"
          onClick={event => {
            const rect = event.currentTarget.getBoundingClientRect()
            if (!rect.width || !rect.height) return
            select(nearestDay(weeks, (event.clientX - rect.left) * 680 / rect.width, top + (event.clientY - rect.top) * height / rect.height))
          }}>
          {weeks.map(({ color, curve }, w) => {
            const key = id + color.slice(1)
            const area = curve + 'V420H-48Z'
            return (
              <g key={color} opacity={w > currentWeek ? 0.23 : 1}>
                <defs>
                  <linearGradient id={key} x1="0" x2="0" y1="0" y2="1">
                    <stop stopColor={color} />
                    <stop offset=".34" stopColor={color} stopOpacity=".42" />
                    <stop offset=".96" stopColor="#101226" stopOpacity=".08" />
                  </linearGradient>
                  <clipPath id={key + '-clip'}><path d={area} /></clipPath>
                  <path id={key + '-line'} d={curve} />
                </defs>
                <path fill="#0d1020" d={area} />
                <path fill={`url(#${key})`} d={area} />
                <use href={'#' + key + '-line'} stroke={color} strokeWidth="3" fill="none" />
                <g clipPath={`url(#${key}-clip)`} fill="none" stroke={color}>
                  {contours.map(y => <use key={y} href={'#' + key + '-line'} y={y} opacity={0.46 - y * 0.002} />)}
                </g>
              </g>
            )
          })}
          {current.days.map(day => <path key={day.date} d={`M${day.x} ${top}V385`} stroke="#cbd2ff" opacity=".14" strokeDasharray="2 6" />)}
        </svg>
        <span aria-hidden="true" style={{
          background: current.color,
          left: `${selected.x / 680 * 100}%`,
          top: `${(selected.y - top) / height * 100}%`,
        }} />
      </div>
      <div className="peaks-days" role="group" aria-label="Day">
        {current.days.map(day => (
          <button key={day.date} type="button" aria-pressed={selected === day} onClick={() => select(day.date)}>
            {weekday.format(Date.parse(day.date))}
          </button>
        ))}
      </div>
      <h2>Weekly merges <span>{monthDay.format(Date.parse(start.date))} – {monthDay.format(Date.parse(end.date))}</span></h2>
      <div className="peaks-weeks" role="group" aria-label="Week beginning">
        {weeks.map(week => {
          const day = week.days[index % 7]
          const first = week.days[0]
          if (!day || !first) return null
          return (
            <button key={week.color} type="button" aria-pressed={week === current} onClick={() => select(day.date)}>
              <span style={{ background: week.color }} />
              {monthDay.format(Date.parse(first.date))}
              <strong style={{ color: week.color }}>{week.total}</strong>
            </button>
          )
        })}
      </div>
    </>
  )
}

function ReviewNext({ params, repo }: Props) {
  const { queue } = useHomeQueue({ params, repo })
  const error = queue.error ? <Retry message="Requests unavailable." retry={queue.retry} /> : null
  if (!queue.value) return error ?? <div role="status">Loading requests…</div>
  const { active, unclaimed } = queue.value.pages
  const items = [...active.requests, ...unclaimed.requests]
  const more = active.next_cursor ?? unclaimed.next_cursor
  const next = items.find(item => item.request.mergeability.status === 'Ready') ?? items[0]
  return (
    <>
      {error}
      <h2>
        {next ? requestMergeabilityLabel(next.request) : 'No active requests'}
        <Link to="/$owner/$repo/requests" params={params}>{items.length}{more && '+'} {items.length === 1 && !more ? 'request' : 'requests'} →</Link>
      </h2>
      {next && <Link to="/$owner/$repo/requests/$requestId" params={{ ...params, requestId: next.request.id }}>{next.request.title}</Link>}
    </>
  )
}
