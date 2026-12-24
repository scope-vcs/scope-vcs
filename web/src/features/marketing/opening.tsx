import { captureMarketingCtaClick } from '@/analytics/diagnostics'
import type { CliPlatform } from '@/api/types'
import { sourceUrl } from '@/components/site-footer'
import { Button } from '@/components/ui/button'
import { ArrowUpRight, LockKeyhole, Terminal } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { ContributorPage } from './composed-pages-demo'
import { defaultExample, examples, folders, type Example, type FolderPath } from './example-repository'
import type { OpeningScene } from './opening-scene'
import type { startSound } from './opening-sound'
import './opening.css'

type Access = Record<Example['id'], readonly FolderPath[]>

const initialAccess = Object.fromEntries(examples.map(example => [example.id, example.folders])) as Access

export function Opening({ platform, sound }: { platform: CliPlatform; sound: boolean }) {
  const [example, setExample] = useState(defaultExample)
  const [access, setAccess] = useState(initialAccess)
  const [merged, setMerged] = useState<readonly Example['id'][]>([])
  const shared = access[example.id]
  const isMerged = merged.includes(example.id)
  const { flare, root } = useOpening(shared, example.changed, isMerged, sound)

  function toggle(path: FolderPath) {
    setAccess(current => {
      const before = current[example.id]
      return { ...current, [example.id]: before.includes(path) ? before.filter(item => item !== path) : [...before, path] }
    })
  }

  function merge() {
    if (!isMerged) flare()
    setMerged(current => isMerged ? current.filter(id => id !== example.id) : [...current, example.id])
  }

  return (
    <div className="opening dark" ref={root}>
      <div aria-hidden className="opening-track"><div className="opening-stage" /></div>

      <section className="opening-title">
        <div aria-hidden className="opening-gate" data-gate="title" />
        <h1><span>Share part of a repository.</span> <span>Keep the rest private.</span></h1>
        <div className="opening-row">
          <p>Scope hosts your Git repository and gives each contributor only the files they need. They propose changes. You decide what to merge.</p>
          <div className="flex flex-wrap items-center gap-x-6 gap-y-2">
            <a className="inline-flex min-h-11 items-center gap-1 text-[15px] font-medium hover:underline" href={sourceUrl}>
              See a live repository <ArrowUpRight aria-hidden className="size-4" />
            </a>
            <Button asChild className="h-11 px-5 text-[15px]">
              <a href="#install" onClick={() => captureMarketingCtaClick({ action: 'scroll_install', platform })}>
                <Terminal aria-hidden /> Set up Scope
              </a>
            </Button>
          </div>
        </div>
      </section>

      <section aria-labelledby="opening-views" className="opening-view">
        <div className="opening-access">
          <h2 id="opening-views">
            <span>Choose what each contributor sees.</span> <span>Test a change before you merge.</span>
          </h2>
          <fieldset>
            <legend className="sr-only">Example views</legend>
            {examples.map(option => (
              <label key={option.id}>
                <input
                  checked={option.id === example.id}
                  id={`view-${option.id}`}
                  name="opening-view"
                  onChange={() => setExample(option)}
                  type="radio"
                />
                {option.person}
              </label>
            ))}
          </fieldset>
          <div aria-label={`Folders shared with the ${example.person}`} className="opening-gate" data-gate="view" role="group">
            {folders.map(({ path }) => (
              <button
                aria-label={`Share ${path}`}
                aria-pressed={shared.includes(path)}
                className="opening-door"
                key={path}
                onClick={() => toggle(path)}
                type="button"
              >
                <span>{path}{!shared.includes(path) && <LockKeyhole aria-hidden />}</span>
              </button>
            ))}
          </div>
          <p aria-live="polite" className="opening-count">{shareSummary(shared.length)}</p>
        </div>
        <ContributorPage
          example={example}
          merged={isMerged}
          onMerge={merge}
          onShare={() => toggle(example.changed)}
          shared={shared}
        />
      </section>
    </div>
  )
}

function shareSummary(shared: number) {
  const hidden = folders.length - shared
  const summary = `${shared} of ${folders.length} folders shared.`
  if (!hidden) return summary
  const rest = shared ? `The other ${hidden === 1 ? 'one never reaches' : `${hidden} never reach`}` : 'They never reach'
  return `${summary} ${rest} their clone, not even by name.`
}

function afterPaint() {
  return new Promise<void>(resolve => {
    requestAnimationFrame(() => setTimeout(resolve))
  })
}

function useOpening(shared: readonly FolderPath[], changed: FolderPath, merged: boolean, playing: boolean) {
  const root = useRef<HTMLDivElement>(null)
  const scene = useRef<OpeningScene | null>(null)
  const sound = useRef<ReturnType<typeof startSound> | null>(null)
  const shot = useRef(0)
  const open = folders.map(({ path }) => shared.includes(path))
  const door = folders.findIndex(({ path }) => path === changed)
  const inside = merged && shared.includes(changed)
  const latest = useRef({ door, inside, open, playing })

  useEffect(() => {
    latest.current = { door, inside, open, playing }
    scene.current?.setOpen(open)
    scene.current?.setContributor(door, inside)
    sound.current?.setOpen(open)
  })

  useEffect(() => {
    if (sound.current) {
      sound.current.setPlaying(playing)
      return
    }
    if (!playing) return
    let disposed = false
    void import('./opening-sound').then(({ startSound }) => {
      if (disposed || sound.current) return
      sound.current = startSound(latest.current.open, shot.current)
    }).catch(() => undefined)
    return () => {
      disposed = true
    }
  }, [playing])

  useEffect(() => () => {
    sound.current?.dispose()
    sound.current = null
  }, [])

  useEffect(() => {
    const element = root.current
    const stage = element?.querySelector<HTMLElement>('.opening-stage')
    const title = element?.querySelector<HTMLElement>('[data-gate="title"]')
    const view = element?.querySelector<HTMLElement>('[data-gate="view"]')
    const second = element?.querySelector<HTMLElement>('.opening-view')
    const access = element?.querySelector<HTMLElement>('.opening-access')
    if (!element || !stage || !title || !view || !second || !access) return
    const fades = element.querySelectorAll<HTMLElement>('.opening-title h1, .opening-row')
    let disposed = false
    const update = () => {
      const { top } = second.getBoundingClientRect()
      const arrival = Math.min(Math.max(1 - top / second.offsetTop, 0), 1)
      const exit = Math.min(Math.max(-top / second.offsetHeight, 0), 1)
      const next = arrival + exit
      if (next === shot.current) return
      shot.current = next
      scene.current?.setShot(arrival)
      sound.current?.setShot(next)
      const progress = arrival.toFixed(3)
      for (const fade of fades) fade.style.setProperty('--shot', progress)
    }
    const flat = () => {
      if (disposed) return
      element.dataset.flat = 'true'
    }
    update()
    window.addEventListener('scroll', update, { passive: true })
    window.addEventListener('resize', update)
    void afterPaint().then(() => import('./opening-scene')).then(({ mountOpening }) => {
      if (disposed) return
      const mounted = mountOpening(stage, { section: second, title, view }, {
        onAligned: amount => access.style.setProperty('--aligned', amount.toFixed(3)),
        onReady: () => {
          if (!disposed) element.dataset.ready = 'true'
        },
      })
      scene.current = mounted
      mounted.setOpen(latest.current.open)
      mounted.setContributor(latest.current.door, latest.current.inside)
      mounted.setShot(Math.min(shot.current, 1))
    }).catch(flat)
    return () => {
      disposed = true
      window.removeEventListener('scroll', update)
      window.removeEventListener('resize', update)
      scene.current?.dispose()
      scene.current = null
    }
  }, [])

  function flare() {
    scene.current?.flare()
    if (latest.current.playing) sound.current?.merge()
  }

  return { flare, root }
}
