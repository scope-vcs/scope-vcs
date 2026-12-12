import { ChevronDown, Folder } from 'lucide-react'
import { useEffect, useRef, useState, type CSSProperties } from 'react'
import { changeSummary, checkout, ExampleRequest, examples, type Example } from './example-request'

const folders = ['docs/', 'sdk/', 'web/', 'api/', 'jobs/']

function ribbon(view: number, paths: string[], drift: number) {
  const count = Math.round(20 / Math.sqrt(paths.length))
  const lines: string[] = []
  paths.forEach((path, index) => {
    const row = folders.indexOf(path)
    const rank = (index + .5) / paths.length - .5
    for (let line = 0; line < count; line++) {
      const spread = line / (count - 1) - .5
      const position = rank + spread * .91 / paths.length
      const start = (row + .5) * 300 / folders.length + spread * 4 + (view - 1) * 4
      const end = (view + .5) * 300 / examples.length + position * 12
      const x = 315 + 45 * spread + 50 * rank
      const y = 150 + (view - 1) * 83 + position * 74 + 6 * Math.sin(position * 6) + 9 * drift
      const tilt = 15 * position + 8 * spread + 12 * drift
      const a = 155 + 66 * spread
      const b = 191 + 48 * spread
      const c = 542 - 53 * spread + 24 * rank
      lines.push(`M0 ${start}C${a} ${start} ${b} ${y - tilt} ${x} ${y}S${c} ${end} 660 ${end}`)
    }
  })
  return lines.join('').replace(/\d+\.\d+/g, value => Number(value).toFixed(1))
}

function strands(view: number, paths: string[]) {
  return {
    d: ribbon(view, paths, -1),
    style: { '--swell': `path("${ribbon(view, paths, 1)}")` } as CSSProperties,
  }
}

const ribbons = examples.map((view, index) => ({
  view,
  path: strands(index, view.folders),
}))

export function RepositoryViewsDemo() {
  const [selected, setSelected] = useState<Example | null>(null)
  const [hovered, setHovered] = useState<Example | null>(null)
  const [intro, setIntro] = useState<'waiting' | 'playing' | 'done'>('waiting')
  const diagram = useRef<HTMLDivElement>(null)
  const example = selected ?? checkout
  const playing = intro === 'playing'
  const active = hovered ?? selected ?? (playing ? checkout : null)
  const showingReply = active && (playing || selected === active)

  useEffect(() => {
    const element = diagram.current
    if (!element || intro === 'done') return
    const motion = window.matchMedia('(prefers-reduced-motion: reduce)')
    if (motion.matches) return
    function stop() {
      setIntro('done')
    }
    const timer = window.setTimeout(() => {
      const bounds = element.getBoundingClientRect()
      const visible = Math.min(bounds.bottom, window.innerHeight) - Math.max(bounds.top, 0)
      if (playing || visible < bounds.height / 2 || document.hidden) stop()
      else setIntro('playing')
    }, playing ? 4200 : 3200)
    motion.addEventListener('change', stop)
    window.addEventListener('pointerdown', stop)
    window.addEventListener('keydown', stop)
    window.addEventListener('wheel', stop, { passive: true })
    return () => {
      window.clearTimeout(timer)
      motion.removeEventListener('change', stop)
      window.removeEventListener('pointerdown', stop)
      window.removeEventListener('keydown', stop)
      window.removeEventListener('wheel', stop)
    }
  }, [intro, playing])

  useEffect(() => {
    if (selected) document.getElementById('example-request')?.scrollIntoView({ block: 'nearest' })
  }, [selected])

  return (
    <section aria-label="Example repository views">
      <div className="view-demo" ref={diagram}>
        <div className="view-label col-span-2" id="repository-label">Your repo</div>
        <div className="view-label col-start-3">Example views</div>
        <ul aria-labelledby="repository-label" className="col-start-1 row-start-2 grid auto-rows-fr">
          {folders.map(folder => (
            <li data-muted={active && !active.folders.includes(folder)} key={folder}>
              <Folder aria-hidden /> {folder}
              {showingReply && active.changes.some(change => change.file.startsWith(folder)) && (
                <span aria-hidden className="view-delta" key={active.id}>+{changeSummary(active).additions}</span>
              )}
            </li>
          ))}
        </ul>
        <svg
          aria-hidden
          className="view-ribbons col-start-2 row-start-2"
          data-reply={showingReply}
          fill="none"
          preserveAspectRatio="none"
          viewBox="0 0 660 300"
        >
          <defs>
            <linearGradient id="pulse-ink">
              <stop stopColor="white" stopOpacity="0" />
              <stop offset=".5" stopColor="white" />
              <stop offset="1" stopColor="white" stopOpacity="0" />
            </linearGradient>
            <mask id="pulse">
              {active && <rect key={active.id + (showingReply ? '-reply' : '')} width="150" height="300" fill="url(#pulse-ink)" />}
            </mask>
          </defs>
          {ribbons.map(({ view, path }) => (
            <g
              data-active={active === view}
              data-muted={active && active !== view}
              data-view={view.id}
              key={view.id}
              stroke={`url(#ink-${view.id})`}
            >
              <linearGradient id={`ink-${view.id}`} gradientUnits="userSpaceOnUse" x2="660">
                <stop stopColor="var(--start)" />
                <stop offset=".5" stopColor="var(--ink)" />
                <stop offset="1" stopColor="var(--end)" />
              </linearGradient>
              <path className="view-strands" {...path} id={`ribbon-${view.id}`} />
              <use href={`#ribbon-${view.id}`} />
            </g>
          ))}
        </svg>
        <div
          aria-label="Example views"
          className="col-start-3 row-start-2 grid grid-rows-3"
          role="group"
          onFocus={() => setIntro('done')}
          onKeyDown={event => {
            if (event.key === 'Escape') {
              setHovered(null)
              setSelected(null)
            }
          }}
        >
          {examples.map(view => (
            <button
              aria-controls="example-request"
              aria-pressed={selected === view}
              className="view-choice"
              data-active={active === view}
              data-view={view.id}
              key={view.id}
              onClick={() => {
                setHovered(null)
                setSelected(selected === view ? null : view)
              }}
              onPointerMove={event => {
                if (event.pointerType !== 'mouse' || hovered === view) return
                setIntro('done')
                setHovered(view)
              }}
              onPointerLeave={() => setHovered(null)}
              type="button"
            >
              <span>
                {view.name}
                <small>{view.question}</small>
                {showingReply && active === view && <small aria-hidden className="view-proposal">Fix proposed</small>}
              </span>
              <span className="sr-only">Includes {view.folders.join(', ')}</span>
              <ChevronDown aria-hidden className="ml-auto size-4 shrink-0 text-muted-foreground max-[940px]:size-3" />
            </button>
          ))}
        </div>
      </div>
      <span className="sr-only" aria-live="polite">
        {selected && `${selected.name}. ${selected.ask} Contributor replied. ${selected.reply}`}
      </span>
      <ExampleRequest example={example} key={selected?.id ?? 'overview'} />
    </section>
  )
}
