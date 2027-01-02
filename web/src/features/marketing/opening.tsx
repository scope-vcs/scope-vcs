import { Button } from '@/components/ui/button'
import { folders, SamplePreview, sampleSelection } from '@/features/onboarding/sample-project'
import { Link } from '@tanstack/react-router'
import { ArrowRight, LockKeyhole } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import type { OpeningScene } from './opening-scene'
import type { startSound } from './opening-sound'
import './opening.css'

function SignUp() {
  return <Link className="inline-flex min-h-11 items-center gap-2 text-sm font-medium hover:underline" params={{ _splat: '' }} search={{ redirect_url: '/' }} to="/sign-up/$">Use my own project <ArrowRight className="size-4" /></Link>
}

export function Opening({ sound }: { sound: boolean }) {
  const [paths, setPaths] = useState(sampleSelection)
  const [merged, setMerged] = useState(false)
  const shared = new Set(folders.filter(path => paths.get('/' + path + '/**') === 'public'))
  const changed = ['sdk', 'docs', 'cli', 'server', 'billing'].find(path => shared.has(path)) ?? 'sdk'
  const { flare, root } = useOpening(shared, changed, merged, sound)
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
      <div aria-hidden className="opening-track"><div className="opening-stage" /></div>
      <section className="opening-title">
        <div aria-hidden className="opening-gate" data-gate="title" />
        <h1><span>Open source part of your project.</span> <span>Keep the rest private.</span></h1>
        <div className="opening-row">
          <p>Share your developer tools and docs without sharing your billing code. Scope hosts it all in one Git repository. Anyone can suggest a fix to the files you share. You decide what to merge.</p>
          <div className="flex flex-wrap items-center gap-x-6 gap-y-2">
            <Button asChild className="h-11 px-5 text-[15px]"><a href="#example">Try an example project <ArrowRight /></a></Button>
            <SignUp />
          </div>
        </div>
      </section>
      <section aria-labelledby="opening-views" className="opening-view" id="example" tabIndex={-1}>
        <div className="opening-access">
          <h2 id="opening-views">What goes in the Public zone?</h2>
          <p className="mt-3 max-w-[44ch] text-pretty text-muted-foreground">A zone groups files. Tap a folder to move it in or out of Public.</p>
          <div aria-label="Public folders" className="opening-gate" data-gate="view" role="group">
            {folders.map(path => (
              <button aria-label={'Share ' + path} aria-pressed={shared.has(path)} className="opening-door" key={path} onClick={() => toggle(path)} type="button">
                <span>{path}/{!shared.has(path) && <LockKeyhole aria-hidden />}</span>
              </button>
            ))}
          </div>
          <p aria-live="polite" className="opening-count">{shared.size} of {folders.length} folders in Public</p>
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

function useOpening(shared: Set<string>, changed: string, merged: boolean, playing: boolean) {
  const root = useRef<HTMLDivElement>(null)
  const scene = useRef<OpeningScene | null>(null)
  const sound = useRef<ReturnType<typeof startSound> | null>(null)
  const shot = useRef(0)
  const open = folders.map(path => shared.has(path))
  const door = folders.indexOf(changed)
  const inside = merged && shared.has(changed)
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
