import { Button } from '@/components/ui/button'
import { CircleCheck, CircleDashed, CircleX, GitMerge, RotateCw, Undo2 } from 'lucide-react'
import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import { folders, type Example, type FolderPath } from './example-repository'

const pages = [
  { id: 'request', label: 'Request' },
  { id: 'home', label: 'Home' },
] as const

const demos = { quickstart: QuickstartDemo, checkout: RetryDemo, limits: TokenBucket }

export function ContributorPage({ example, merged, onMerge, onShare, shared }: {
  example: Example
  merged: boolean
  onMerge: () => void
  onShare: () => void
  shared: readonly FolderPath[]
}) {
  const [page, setPage] = useState<(typeof pages)[number]['id']>('request')
  const Demo = demos[example.id]
  const visible = shared.includes(example.changed)
  return (
    <div className="landing-window">
      <div className="landing-bar">
        <span className="truncate font-mono text-xs text-muted-foreground">example/platform</span>
        <Switch label="Page" onChange={setPage} options={pages} value={page} />
      </div>
      {page === 'home' && <CustomHome example={example} merged={merged} shared={shared} />}
      {page === 'request' && (
        <div className="landing-page">
          <div>
            <p className="text-[13px] text-muted-foreground">Request from the <span className="font-medium text-foreground">{example.person}</span></p>
            <h3 className="mt-1.5 text-xl leading-snug font-semibold tracking-[-0.025em] text-balance">{example.ask}</h3>
            {visible && <p className="mt-1.5 text-sm leading-6 text-pretty text-muted-foreground">{example.reply}</p>}
          </div>
          {visible ? (
            <>
              <Demo key={example.id} />
              <div className="mt-auto flex items-center gap-4">
                <Button className="h-10 px-4" onClick={onMerge} type="button" variant={merged ? 'secondary' : 'default'}>
                  {merged ? <Undo2 aria-hidden /> : <GitMerge aria-hidden />} {merged ? 'Undo' : 'Merge'}
                </Button>
                <p className="text-sm text-success-strong" role="status">{merged && 'Merged'}</p>
              </div>
            </>
          ) : (
            <div className="flex flex-1 flex-col items-start justify-center gap-4 text-sm text-muted-foreground">
              <p><code className="text-foreground">{example.changed}</code> is hidden from this view.</p>
              <Button onClick={onShare} type="button" variant="secondary">Share {example.changed}</Button>
            </div>
          )}
        </div>
      )}
    </div>
  )
}

function Switch<Value extends string>({ label, onChange, options, value }: {
  label: string
  onChange: (value: Value) => void
  options: readonly { id: Value; label: string }[]
  value: Value
}) {
  return (
    <div aria-label={label} className="flex w-fit rounded-md bg-secondary p-0.5 text-xs font-medium" role="group">
      {options.map(option => (
        <button
          aria-pressed={value === option.id}
          className="min-h-8 rounded-sm px-3 text-muted-foreground hover:text-foreground aria-pressed:bg-border-strong aria-pressed:text-foreground"
          key={option.id}
          onClick={() => onChange(option.id)}
          type="button"
        >
          {option.label}
        </button>
      ))}
    </div>
  )
}

const versions = [
  { id: 'before', label: 'Before' },
  { id: 'after', label: 'After' },
] as const

type Version = (typeof versions)[number]['id']

function Step({ children, meta, ok }: { children: ReactNode; meta?: string; ok: boolean }) {
  const Icon = ok ? CircleCheck : CircleX
  return (
    <li className="flex items-center gap-2.5 border-b border-border py-2.5 text-sm last:border-0">
      <Icon aria-hidden className={`size-4 shrink-0 ${ok ? 'text-success-strong' : 'text-danger-strong'}`} />
      {children}
      {meta && <span className={`ml-auto text-xs ${ok ? 'text-muted-foreground' : 'text-danger-strong'}`}>{meta}</span>}
    </li>
  )
}

const maxAttempts = 3

function RetryDemo() {
  const [version, setVersion] = useState<Version>('after')
  const [attempts, setAttempts] = useState(2)
  const charges = version === 'after' ? 1 : attempts
  const ok = charges === 1
  return (
    <div>
      <div className="flex items-center justify-between gap-3">
        <Switch label="Version" onChange={setVersion} options={versions} value={version} />
        <Button onClick={() => setAttempts(attempts === maxAttempts ? 1 : attempts + 1)} size="sm" type="button" variant="secondary">
          <RotateCw aria-hidden /> {attempts === maxAttempts ? 'Start over' : 'Retry'}
        </Button>
      </div>
      <div aria-live="polite" className="mt-4 grid grid-cols-2 gap-4">
        <Count label={attempts === 1 ? 'attempt' : 'attempts'} value={attempts} />
        <Count label={ok ? 'charge' : 'charges'} tone={ok ? 'text-success-strong' : 'text-danger-strong'} value={charges} />
      </div>
      <ol className="mt-3 min-h-[7.75rem]">
        {Array.from({ length: attempts }, (_, index) => index + 1).map(attempt => (
          <Step key={attempt} meta={attempt === 1 ? 'Charged' : version === 'after' ? 'Same payment key' : 'Charged again'} ok={attempt === 1 || version === 'after'}>
            Attempt {attempt}
          </Step>
        ))}
      </ol>
    </div>
  )
}

function Count({ label, tone = '', value }: { label: string; tone?: string; value: number }) {
  return (
    <p className="flex items-baseline gap-2 text-sm text-muted-foreground">
      <span className={`text-4xl leading-none font-semibold tracking-[-0.04em] tabular-nums ${tone || 'text-foreground'}`}>
        <span className="landing-pop" key={value}>{value}</span>
      </span>
      {label}
    </p>
  )
}

function QuickstartDemo() {
  const [version, setVersion] = useState<Version>('after')
  const after = version === 'after'
  return (
    <div>
      <Switch label="Version" onChange={setVersion} options={versions} value={version} />
      <ol aria-live="polite" className="mt-3">
        <Step ok>Create an account</Step>
        {after && <Step ok>Create an API key</Step>}
        <Step meta={after ? 'It ran' : 'Missing API key'} ok={after}>Run the example</Step>
      </ol>
    </div>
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
    <div className="space-y-3" ref={root}>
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
        <div aria-hidden className="relative h-4 text-[10px] text-muted-foreground">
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

type Item = { title: string; state: 'done' | 'failed' | 'waiting'; meta?: string }

const itemIcons = {
  done: { Icon: CircleCheck, label: 'Done', tone: 'text-success-strong' },
  failed: { Icon: CircleX, label: 'Failed', tone: 'text-danger-strong' },
  waiting: { Icon: CircleDashed, label: 'Waiting', tone: 'text-muted-foreground' },
}

function HomeList({ items, title }: { items: readonly Item[]; title: string }) {
  return (
    <section>
      <h4 className="border-b border-border pb-1.5 text-xs font-semibold">{title}</h4>
      <ul className="mt-1">
        {items.map(({ meta, state, title: item }) => {
          const { Icon, label, tone } = itemIcons[state]
          return (
            <li className="flex items-center gap-2 py-1.5 text-[13px]" key={item}>
              <Icon aria-label={label} className={`size-3.5 shrink-0 ${tone}`} />
              <span className="truncate">{item}</span>
              {meta && <span className={`ml-auto shrink-0 text-xs ${state === 'failed' ? tone : 'text-muted-foreground'}`}>{meta}</span>}
            </li>
          )
        })}
      </ul>
    </section>
  )
}

type HomeProps = { merged: boolean; request: readonly Item[] }

const homes = { quickstart: DocsHome, checkout: PaymentsHome, limits: OnCallHome }

function CustomHome({ example, merged, shared }: { example: Example; merged: boolean; shared: readonly FolderPath[] }) {
  const Home = homes[example.id]
  const request: Item[] = shared.includes(example.changed)
    ? [{ title: example.ask, state: merged ? 'done' : 'waiting', meta: merged ? 'Merged' : 'In review' }]
    : []
  return (
    <div className="landing-page">
      <p className="text-[13px] text-muted-foreground">Home for the <span className="font-medium text-foreground">{example.person}</span></p>
      <Home merged={merged} request={request} />
      <section className="mt-auto">
        <h4 className="text-xs font-semibold">Folders</h4>
        <ul className="mt-2 flex min-h-7 flex-wrap gap-1.5 font-mono text-xs">
          {folders.filter(({ path }) => shared.includes(path)).map(({ path }) => (
            <li className="rounded-md bg-secondary px-2.5 py-1.5" key={path}>{path}</li>
          ))}
          {!shared.length && <li className="py-1.5 font-sans text-muted-foreground">No folders shared</li>}
        </ul>
      </section>
    </div>
  )
}

function DocsHome({ request }: HomeProps) {
  return (
    <>
      <div className="rounded-lg bg-success-soft px-4 py-3">
        <h3 className="text-xl font-semibold tracking-[-0.02em]">Release 2.4 ships Thursday</h3>
        <p className="mt-0.5 text-[13px] text-success-strong">Finish the guides by Wednesday at 5pm.</p>
      </div>
      <HomeList
        items={[
          ...request,
          { title: 'Explain webhook signatures', state: 'done', meta: 'Merged' },
          { title: 'Write the 2.4 release notes', state: 'waiting', meta: 'Not started' },
        ]}
        title="Guides for this release"
      />
    </>
  )
}

function PaymentsHome({ request }: HomeProps) {
  return (
    <>
      <div>
        <h3 className="text-xl font-semibold tracking-[-0.02em]">Welcome to the payments work</h3>
        <p className="mt-1 text-sm leading-6 text-pretty text-muted-foreground">Clone the repository, make your change, then send it as a request.</p>
      </div>
      <code className="block rounded-md bg-secondary px-3 py-2.5 text-xs">scope clone example/platform</code>
      <HomeList items={[...request, { title: 'Show the card error next to the field', state: 'done', meta: 'Merged' }]} title="Your requests" />
    </>
  )
}

function OnCallHome({ merged, request }: HomeProps) {
  const stats = [
    { value: 1, label: 'Failing run', tone: 'text-danger-strong' },
    { value: request.length && !merged ? 1 : 0, label: 'In review', tone: 'text-foreground' },
    { value: request.length && merged ? 6 : 5, label: 'Merged this week', tone: 'text-success-strong' },
  ]
  return (
    <>
      <div className="grid grid-cols-3 gap-2">
        {stats.map(({ label, tone, value }) => (
          <p className="rounded-md border border-border px-3 py-2.5 text-xs text-muted-foreground" key={label}>
            <span className={`mb-1 block text-3xl leading-none font-semibold tabular-nums ${tone}`}>{value}</span>{label}
          </p>
        ))}
      </div>
      <HomeList
        items={[
          { title: 'Nightly job retries', state: 'failed', meta: 'Failed 12m ago' },
          { title: 'API tests', state: 'done', meta: 'Passed 1h ago' },
        ]}
        title="Runs"
      />
      {request.length > 0 && <HomeList items={request} title="Requests" />}
    </>
  )
}
