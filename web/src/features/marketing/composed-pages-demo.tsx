import { ScopeMark } from '@/components/scope-logo'
import { ArrowRight, ChevronRight, CircleCheck, CircleDashed, CircleX, FolderOpen, History, Sparkles } from 'lucide-react'
import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react'

export type ComposedKind = 'request' | 'home'

const captions: Record<ComposedKind, [string, string]> = {
  request: ['Standard view', 'Author presentation'],
  home: ['Standard home', 'Custom home'],
}

export function ComposedPagesDemo({ kind }: { kind: ComposedKind }) {
  const [side, setSide] = useState<'standard' | 'composed'>('composed')
  const crumb = kind === 'request' ? 'gateway  /  requests  /  #77' : 'gateway'
  const [standardCaption, composedCaption] = captions[kind]
  return (
    <div className="grid gap-x-6 gap-y-4 md:grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)]">
      <div aria-label="Version" className="flex w-fit gap-1 rounded-md bg-secondary p-1 text-xs font-medium md:hidden" role="group">
        {([['standard', standardCaption], ['composed', composedCaption]] as const).map(([value, label]) => (
          <button
            aria-pressed={side === value}
            className="rounded-sm px-3 py-1.5 text-muted-foreground aria-pressed:bg-card aria-pressed:text-foreground aria-pressed:shadow-(--shadow-card)"
            key={value}
            onClick={() => setSide(value)}
            type="button"
          >
            {label}
          </button>
        ))}
      </div>
      <figure className={`flex min-w-0 flex-col ${side === 'composed' ? 'max-md:hidden' : ''}`}>
        <figcaption className="mb-2 text-xs text-muted-foreground max-md:hidden">{standardCaption}</figcaption>
        <Window crumb={crumb} dimmed>{kind === 'request' ? <StandardRequest /> : <StandardHome />}</Window>
      </figure>
      <ArrowRight aria-hidden className="mx-auto size-5 self-center text-muted-foreground max-md:hidden" />
      <figure className={`flex min-w-0 flex-col ${side === 'standard' ? 'max-md:hidden' : ''}`}>
        <figcaption className="mb-2 flex items-center gap-1.5 text-xs font-medium text-success-strong max-md:hidden">
          <Sparkles aria-hidden className="size-3.5" />{composedCaption}
        </figcaption>
        <Window crumb={crumb} raised>{kind === 'request' ? <PresentedRequest /> : <CustomHome />}</Window>
      </figure>
    </div>
  )
}

function Window({ crumb, dimmed, raised, children }: { crumb: string; dimmed?: boolean; raised?: boolean; children: ReactNode }) {
  return (
    <div className={`landing-mini-window flex-1 ${dimmed ? 'opacity-75' : ''}`} data-raised={raised ? true : undefined}>
      <div className="landing-mini-bar"><span aria-hidden className="size-2 rounded-full bg-border-strong" />{crumb}</div>
      <div className="landing-enter space-y-4 p-5 sm:p-6" key={crumb}>{children}</div>
    </div>
  )
}

function PageTitle({ children }: { children: ReactNode }) {
  return <h3 className="text-lg leading-snug font-semibold tracking-[-0.02em] text-balance">{children}</h3>
}

function RequestHeader() {
  return (
    <>
      <PageTitle>Rate-limit API keys with a token bucket</PageTitle>
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2 text-xs">
        <span className="flex items-center gap-1.5 font-medium text-success-strong"><CircleCheck aria-hidden className="size-3.5" />Ready to merge</span>
        <span className="text-muted-foreground">7 checks passed</span>
        <span className="ml-auto inline-flex h-7 items-center rounded-md bg-foreground px-3 font-medium text-background">Merge</span>
      </div>
    </>
  )
}

function StandardRequest() {
  return (
    <>
      <RequestHeader />
      <div className="space-y-2 border-t border-border pt-4 text-[13px] leading-5 text-pretty">
        <p>Replaces the fixed one-second window with a token bucket.</p>
        <p>Each API key holds up to <strong>20 tokens</strong> and regains <strong>5 per second</strong>. A request spends one token. With none left, the gateway turns requests away until the bucket refills.</p>
      </div>
    </>
  )
}

function PresentedRequest() {
  return (
    <>
      <RequestHeader />
      <TokenBucket />
    </>
  )
}


const capacity = 20
const refillPerSecond = 5
const minRate = 1
const maxRate = 15
const stripPixelsPerSecond = 56
const historyMs = 10_000
const reducedMotionTickMs = 1000
const pauseGapMs = 1500

type Sent = { id: number; at: number; ok: boolean }
type Simulation = { tokens: number; nextAt: number; last: number; sent: Sent[]; id: number }

function advance(sim: Simulation, now: number, rate: number) {
  if (now - sim.last > pauseGapMs) {
    sim.last = now
    sim.nextAt = Math.max(sim.nextAt, now)
  }
  sim.tokens = Math.min(capacity, sim.tokens + refillPerSecond * (now - sim.last) / 1000)
  sim.last = now
  while (sim.nextAt <= now) {
    const ok = sim.tokens >= 1
    if (ok) sim.tokens -= 1
    sim.sent.push({ id: sim.id++, at: sim.nextAt, ok })
    sim.nextAt += 1000 / rate
  }
  while ((sim.sent[0]?.at ?? now) < now - historyMs) sim.sent.shift()
}

function bucketStatus(tokens: number, rate: number, limited: number) {
  if (limited > 0) return { tone: 'text-danger-strong', text: `${limited} of ${rate} get 429` }
  if (rate > refillPerSecond) return { tone: 'text-warning-strong', text: `Draining · empty in ${Math.max(1, Math.ceil(tokens / (rate - refillPerSecond)))}s` }
  if (rate < refillPerSecond && tokens < capacity - 0.05) return { tone: 'text-success-strong', text: 'All OK · refilling' }
  return { tone: 'text-success-strong', text: 'All OK' }
}

function TokenBucket() {
  const [rate, setRate] = useState(3)
  const [view, setView] = useState<{ now: number; tokens: number; sent: Sent[] }>({ now: 0, tokens: capacity, sent: [] })
  const [visible, setVisible] = useState(false)
  const root = useRef<HTMLDivElement>(null)
  const sim = useRef<Simulation | null>(null)
  const rateRef = useRef(rate)

  useEffect(() => {
    const element = root.current
    if (!element) return
    const observer = new IntersectionObserver(([entry]) => setVisible(entry?.isIntersecting ?? false))
    observer.observe(element)
    return () => observer.disconnect()
  }, [])

  useEffect(() => {
    if (!visible) return
    const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    let handle = 0
    const step = () => {
      const time = performance.now()
      sim.current ??= { tokens: capacity, nextAt: time, last: time, sent: [], id: 0 }
      advance(sim.current, time, rateRef.current)
      setView({ now: time, tokens: sim.current.tokens, sent: [...sim.current.sent] })
      schedule(reducedMotionTickMs)
    }
    const schedule = (delay: number) => {
      handle = reducedMotion ? window.setTimeout(step, delay) : requestAnimationFrame(step)
    }
    schedule(0)
    return () => reducedMotion ? window.clearTimeout(handle) : cancelAnimationFrame(handle)
  }, [visible])

  function changeRate(next: number) {
    rateRef.current = next
    setRate(next)
    if (sim.current) sim.current.nextAt = Math.min(sim.current.nextAt, performance.now() + 1000 / next)
  }

  const { now, tokens, sent } = view
  const limited = sent.filter(({ at, ok }) => !ok && at > now - 1000).length
  const status = bucketStatus(tokens, rate, limited)
  const over = rate > refillPerSecond
  return (
    <div className="space-y-4 rounded-md border border-border p-4" ref={root}>
      <div>
        <label className="flex items-baseline justify-between gap-3 text-xs" htmlFor="landing-request-rate">
          <span className="text-muted-foreground">Requests per second</span>
          <span className={`font-mono font-semibold tabular-nums ${over ? 'text-danger-strong' : ''}`}>
            <span className="landing-pop" key={rate}>{rate}</span>/s
          </span>
        </label>
        <input
          aria-valuetext={`${rate} requests per second`}
          className="landing-range mt-1"
          data-over={over ? true : undefined}
          id="landing-request-rate"
          max={maxRate}
          min={minRate}
          onChange={event => changeRate(Number(event.target.value))}
          style={{ '--fill': `${(rate - minRate) / (maxRate - minRate) * 100}%` } as CSSProperties}
          type="range"
          value={rate}
        />
        <div aria-hidden className="relative h-4 text-[10px] text-muted-foreground" data-optional>
          <span className="landing-range-mark flex flex-col items-center" style={{ '--at': (refillPerSecond - minRate) / (maxRate - minRate) } as CSSProperties}>
            <span className="h-1.5 w-px bg-border-strong" />refill
          </span>
        </div>
      </div>
      <div>
        <div className="mb-1.5 flex items-baseline justify-between gap-3 text-xs">
          <span className="text-muted-foreground">Tokens</span>
          <span className="font-mono tabular-nums"><span className={tokens < 1 ? 'font-semibold text-danger-strong' : 'font-semibold'}>{Math.floor(tokens)}</span> / {capacity}</span>
        </div>
        <div aria-hidden className="grid grid-cols-10 gap-1">
          {Array.from({ length: capacity }, (_, slot) => `token-${slot}`).map((slot, position) => (
            <span className="landing-token" key={slot}>
              <span style={{ scale: `${Math.min(1, Math.max(0, tokens - position))} 1` }} />
            </span>
          ))}
        </div>
      </div>
      <div>
        <div className="mb-1.5 flex items-baseline justify-between gap-3 text-xs">
          <span className="text-muted-foreground">Responses</span>
          <span className={`tabular-nums ${status.tone}`}>{status.text}</span>
        </div>
        <div aria-hidden className="relative h-6 overflow-hidden rounded-sm bg-secondary">
          {sent.map(({ id, at, ok }) => (
            <span className="landing-response" data-ok={ok ? true : undefined} key={id} style={{ translate: `${-(now - at) / 1000 * stripPixelsPerSecond}px 0` }} />
          ))}
        </div>
        <span aria-live="polite" className="sr-only">{limited > 0 ? 'The bucket is empty. Some requests get 429.' : ''}</span>
      </div>
    </div>
  )
}


function SectionHeading({ children, count }: { children: ReactNode; count?: number }) {
  return (
    <div className="flex items-center gap-2 border-b border-border pb-1.5 text-xs font-semibold">
      {children}{count !== undefined && <span className="font-normal text-muted-foreground">{count}</span>}
    </div>
  )
}

function Row({ children, meta }: { children: ReactNode; meta?: string }) {
  return (
    <div className="flex items-baseline gap-3 py-1.5 text-xs">
      {meta && <span className="w-12 shrink-0 text-[11px] text-muted-foreground">{meta}</span>}
      <span className="min-w-0 truncate">{children}</span>
    </div>
  )
}

function NeedsMe({ items }: { items: string[] }) {
  return (
    <div>
      <SectionHeading count={items.length}>Needs me</SectionHeading>
      {items.map(item => <Row key={item}>{item}</Row>)}
    </div>
  )
}

function WhatChanged() {
  return (
    <div>
      <SectionHeading>What changed</SectionHeading>
      <Row meta="2h ago">Document the new limits</Row>
      <Row meta="5h ago">Add a canary step to deploys</Row>
    </div>
  )
}

function StandardHome() {
  const icon = 'flex size-9 items-center justify-center rounded-lg border border-border bg-card text-foreground'
  return (
    <>
      <PageTitle>gateway</PageTitle>
      <p className="text-[13px] leading-5">Public API gateway.</p>
      <div aria-hidden className="grid grid-cols-3 justify-items-center text-[11px] text-muted-foreground">
        <span className="flex flex-col items-center gap-1.5"><span className={icon}><FolderOpen className="size-4" /></span>48 files</span>
        <span className="flex flex-col items-center gap-1.5"><span className="flex size-9 items-center justify-center rounded-lg bg-success"><ScopeMark className="size-4 bg-success-foreground" /></span>3 open requests</span>
        <span className="flex flex-col items-center gap-1.5"><span className={icon}><History className="size-4" /></span>Updates</span>
      </div>
      <NeedsMe items={['Rate-limit API keys with a token bucket']} />
      <WhatChanged />
      <div className="flex items-center justify-between gap-3 text-xs">
        <span className="inline-flex h-7 items-center gap-1.5 rounded-md bg-secondary px-2.5 font-medium">All requests <ArrowRight aria-hidden className="size-3" /></span>
        <span className="flex items-center gap-1 text-muted-foreground"><ChevronRight aria-hidden className="size-3" />README</span>
      </div>
    </>
  )
}

const releaseStats = [
  { value: 2, label: 'Need review', tone: 'text-foreground' },
  { value: 1, label: 'Failing run', tone: 'text-danger-strong' },
  { value: 5, label: 'Merged this week', tone: 'text-success-strong' },
] as const

const shipList = [
  { item: 'Docs for the new limits', state: 'done' },
  { item: 'Load test at 2× peak', state: 'done' },
  { item: 'End-to-end tests', state: 'failed', meta: 'Failed' },
  { item: 'Rate-limit API keys', state: 'waiting', meta: '#77 in review' },
] as const

function CustomHome() {
  return (
    <>
      <PageTitle>gateway</PageTitle>
      <div className="rounded-lg bg-success-soft px-4 py-3 text-success-strong">
        <div className="flex items-center justify-between gap-3 text-[11px] font-semibold tracking-[0.12em] uppercase">
          Release 2.4
          <span className="rounded-full bg-success px-2 py-0.5 tracking-normal text-success-foreground normal-case">2 days left</span>
        </div>
        <div className="mt-1 text-xl font-semibold tracking-[-0.02em] text-foreground">Ships Thursday</div>
        <div className="text-xs" data-optional>Main freezes Wednesday at 5pm.</div>
      </div>
      <div className="grid grid-cols-3 gap-2">
        {releaseStats.map(({ value, label, tone }) => (
          <div className="rounded-md border border-border px-2.5 py-2" key={label}>
            <div className={`text-2xl leading-none font-semibold tabular-nums ${tone}`}>{value}</div>
            <div className="mt-1 truncate text-[11px] text-muted-foreground">{label}</div>
          </div>
        ))}
      </div>
      <div>
        <SectionHeading>Ship list</SectionHeading>
        {shipList.map(entry => (
          <div className="flex items-center gap-2 py-1.5 text-xs max-md:py-1" key={entry.item}>
            {entry.state === 'done' && <CircleCheck aria-label="Done" className="size-3.5 shrink-0 text-success-strong" />}
            {entry.state === 'failed' && <CircleX aria-label="Failed" className="size-3.5 shrink-0 text-danger-strong" />}
            {entry.state === 'waiting' && <CircleDashed aria-label="Waiting" className="size-3.5 shrink-0 text-muted-foreground" />}
            <span className={entry.state === 'done' ? 'text-muted-foreground line-through decoration-border-strong' : ''}>{entry.item}</span>
            {'meta' in entry && <span className={`ml-auto shrink-0 text-[11px] ${entry.state === 'failed' ? 'text-danger-strong' : 'text-muted-foreground'}`}>{entry.meta}</span>}
          </div>
        ))}
      </div>
    </>
  )
}
