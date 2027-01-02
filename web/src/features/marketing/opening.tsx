import { Button } from '@/components/ui/button'
import { folders, SamplePreview, sampleSelection } from '@/features/onboarding/sample-project'
import { Link } from '@tanstack/react-router'
import { ArrowDown, ArrowRight, LockKeyhole } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import type { OpeningScene } from './opening-scene'
import type { startSound } from './opening-sound'
import { doorNames, OpeningTour, tour } from './opening-tour'
import './opening.css'

export function SignUp({ primary }: { primary?: boolean }) {
  const link = <Link params={{ _splat: '' }} search={{ redirect_url: '/' }} to="/sign-up/$">Use my own project <ArrowRight className="size-4" /></Link>
  return primary ? <Button asChild className="h-11 px-5 text-[15px]">{link}</Button>
    : <Button asChild className="h-11 px-0 hover:bg-transparent hover:underline dark:hover:bg-transparent" variant="ghost">{link}</Button>
}

export function Opening({ sound }: { sound: boolean }) {
  const [paths, setPaths] = useState(sampleSelection)
  const [merged, setMerged] = useState(false)
  const shared = new Set(folders.filter(path => paths.get('/' + path + '/**') === 'public'))
  const changed = ['sdk', 'docs', 'cli', 'server', 'billing'].find(path => shared.has(path)) ?? 'sdk'
  const [accepted, setAccepted] = useState(false)
  const [stop, setStop] = useState(0)
  const [next, setNext] = useState(1)
  const toured = tour[stop - 1]
  const { flare, root } = useOpening(toured
    ? { open: folders.map(path => !!toured.open?.includes(path)), door: folders.indexOf(toured.visitor), inside: accepted && !!toured.fix }
    : { open: folders.map(path => shared.has(path)), door: folders.indexOf(changed), inside: merged && shared.has(changed) }, sound, setStop, setNext)
  function toggle(path: string) {
    const next = new Map(paths)
    const rule = '/' + path + '/**'
    if (next.get(rule) === 'public') {
      if (path === 'server') next.set(rule, 'team')
      else next.delete(rule)
    } else next.set(rule, 'public')
    setPaths(next)
    setMerged(false)
  }
  return (
    <div className="opening dark" ref={root}>
      <div className="opening-story">
        <div aria-hidden className="opening-track"><div className="opening-stage" /></div>
        <section className="opening-title" data-stop>
          <div aria-hidden className="opening-gate" />
          <h1><span>Share part of your code.</span> <span>Keep the rest private.</span></h1>
          <div className="opening-row">
            <p>Scope is a home for your software project, like GitHub, except you choose who can see each folder. Open some to everyone, some to your team, and keep the rest to yourself.</p>
            <div className="flex flex-wrap items-center gap-x-6 gap-y-2">
              <Button asChild className="h-11 px-5 text-[15px]"><a href="#example">Try it without an account <ArrowRight /></a></Button>
              <SignUp />
            </div>
          </div>
        </section>
        <button className="opening-cue" onClick={() => root.current?.querySelectorAll('[data-stop]')[next]?.scrollIntoView()} type="button">
          {next === 1 ? 'See how it works' : `Next: ${tour[next - 1]?.name ?? 'Try it yourself'}`}<ArrowDown aria-hidden />
        </button>
        <OpeningTour accepted={accepted} onAccept={() => {
          if (!accepted) flare()
          setAccepted(!accepted)
        }} />
      </div>
      <section aria-labelledby="opening-views" className="opening-view" data-stop id="example" tabIndex={-1}>
        <div className="opening-access">
          <h2 id="opening-views">Now you try. Which doors would you open?</h2>
          <p className="mt-3 max-w-[46ch] text-pretty text-muted-foreground">Tap a door to open it to everyone, or tap again to close it. The list shows which files each person would see. It’s only a sample, so you can’t break anything.</p>
          <div aria-label="Folders open to everyone" className="opening-gate" role="group">
            {folders.map(path => (
              <button aria-label={`Open ${doorNames[path]} to everyone`} aria-pressed={shared.has(path)} className="opening-door" data-open={shared.has(path)} key={path} onClick={() => toggle(path)} type="button">
                <span>{doorNames[path]}<code>{path}/{!shared.has(path) && <LockKeyhole aria-hidden />}</code></span>
              </button>
            ))}
          </div>
          <p aria-live="polite" className="opening-count">{shared.size} of {folders.length} open to everyone</p>
        </div>
        <SamplePreview paths={paths} finish={<SignUp />} merged={merged} onMerge={() => {
          if (!merged) flare()
          setMerged(!merged)
        }} />
      </section>
    </div>
  )
}

function afterPaint() {
  return new Promise<void>(resolve => {
    requestAnimationFrame(() => setTimeout(resolve))
  })
}

type Doors = { open: boolean[]; door: number; inside: boolean }

function useOpening({ open, door, inside }: Doors, playing: boolean, onStop: (stop: number) => void, onNext: (next: number) => void) {
  const root = useRef<HTMLDivElement>(null)
  const scene = useRef<OpeningScene | null>(null)
  const sound = useRef<ReturnType<typeof startSound> | null>(null)
  const shot = useRef(0)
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
    if (!element || !stage) return
    const stops = [...element.querySelectorAll<HTMLElement>('[data-stop]')].flatMap(section => {
      const gate = section.querySelector<HTMLElement>('.opening-gate')
      return gate ? [{ section, gate }] : []
    })
    const fades = element.querySelectorAll<HTMLElement>('.opening-title h1, .opening-row')
    const end = stops.length - 1
    let position = 0
    let disposed = false
    const update = () => {
      const tops = stops.map(({ section }) => section.getBoundingClientRect().top)
      const index = Math.max(tops.filter(top => top <= 0).length - 1, 0)
      const top = tops[index] ?? 0
      const length = (tops[index + 1] ?? top + (stops[index]?.section.offsetHeight ?? 1)) - top
      const next = index + Math.min(Math.max(-top / length, 0), 1)
      if (next === position) return
      position = next
      const arrival = Math.min(position, end)
      shot.current = arrival / end + position - arrival
      scene.current?.setShot(arrival)
      sound.current?.setShot(shot.current)
      onStop(Math.round(arrival))
      onNext(Math.min(Math.floor(arrival + 0.02) + 1, end))
      stops.forEach(({ section }, stop) => section.style.setProperty('--nearby', Math.min(Math.max(2.2 - Math.abs(arrival - stop) * 3, 0), 1).toFixed(3)))
      const progress = Math.min(position, 1).toFixed(3)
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
      const mounted = mountOpening(stage, stops, {
        onAligned: (near, amount) => stops.forEach(({ section }, index) => section.style.setProperty('--aligned', index === near ? amount.toFixed(3) : '0')),
        onReady: () => {
          if (!disposed) element.dataset.ready = 'true'
        },
      })
      scene.current = mounted
      mounted.setOpen(latest.current.open)
      mounted.setContributor(latest.current.door, latest.current.inside)
      mounted.setShot(Math.min(position, end))
    }).catch(flat)
    return () => {
      disposed = true
      window.removeEventListener('scroll', update)
      window.removeEventListener('resize', update)
      scene.current?.dispose()
      scene.current = null
    }
  }, [onNext, onStop])

  function flare() {
    scene.current?.flare()
    if (latest.current.playing) sound.current?.merge()
  }

  return { flare, root }
}
