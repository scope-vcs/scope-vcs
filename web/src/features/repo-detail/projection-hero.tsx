import { useThemeType } from '@/lib/use-theme-type'
import { useEffect, useRef, useState } from 'react'
import type { ProjectionPhase, ProjectionScene } from './projection-scene'
import './projection.css'

const phases: { phase: ProjectionPhase; label: string; at: number }[] = [
  { phase: 'repo', label: 'repository', at: 1 },
  { phase: 'public', label: 'public view', at: 4 },
  { phase: 'request', label: 'request', at: 6.2 },
  { phase: 'merged', label: 'merged', at: 7.9 },
]
const label = 'One repository with public and private files. Only the public files project into the public view. An edited public file returns as a request and merges back into its slot.'

export function ProjectionHero() {
  const stage = useRef<HTMLDivElement>(null)
  const scene = useRef<ProjectionScene | null>(null)
  const [phase, setPhase] = useState<ProjectionPhase>('repo')
  const [failed, setFailed] = useState(false)
  const [playing, setPlaying] = useState(true)
  const mode = useThemeType()

  useEffect(() => {
    let disposed = false
    const refresh = () => scene.current?.refresh()
    const motion = matchMedia('(prefers-reduced-motion: reduce)')
    void import('./projection-scene').then(({ mountProjection }) => {
      if (disposed || !stage.current) return
      scene.current = mountProjection(stage.current, { label, onPhase: setPhase })
    }).catch(() => {
      if (!disposed) setFailed(true)
    })
    window.addEventListener('scope-appearance-change', refresh)
    motion.addEventListener('change', refresh)
    return () => {
      disposed = true
      window.removeEventListener('scope-appearance-change', refresh)
      motion.removeEventListener('change', refresh)
      scene.current?.dispose()
      scene.current = null
    }
  }, [])

  useEffect(() => scene.current?.refresh(), [mode])

  if (failed) return <p className="scope-projection-fallback">{label}</p>
  return (
    <div className="scope-projection" ref={stage}>
      <div aria-hidden className="scope-projection-pins">
        <span data-pin="repo"><i />repository</span>
        <span data-pin="priv">
          <svg fill="none" stroke="currentColor" strokeLinecap="round" strokeLinejoin="round" strokeWidth="1.6" viewBox="0 0 16 16">
            <rect height="6.5" rx="1.5" width="9" x="3.5" y="7" />
            <path d="M5.5 7V5a2.5 2.5 0 0 1 5 0v2" />
          </svg>
          private
        </span>
        <span data-pin="view"><i />public view</span>
        <span data-pin="req">request</span>
      </div>
      <div aria-label="Animation steps" className="scope-projection-phases" role="group">
        <button
          aria-label={playing ? 'Pause animation' : 'Play animation'}
          className="scope-projection-toggle"
          onClick={() => {
            scene.current?.setPlaying(!playing)
            setPlaying(!playing)
          }}
          type="button"
        >
          <svg aria-hidden fill="currentColor" viewBox="0 0 16 16">
            {playing ? <path d="M4.5 3h2.5v10H4.5zM9 3h2.5v10H9z" /> : <path d="M5 3l8 5-8 5z" />}
          </svg>
        </button>
        {phases.map(step => (
          <button
            aria-pressed={phase === step.phase}
            data-phase={step.phase}
            key={step.phase}
            onClick={() => scene.current?.jump(step.at)}
            type="button"
          >
            {step.label}
          </button>
        ))}
      </div>
    </div>
  )
}
