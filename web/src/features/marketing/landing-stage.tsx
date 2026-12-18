import { ArrowLeft, ArrowRight, ArrowUp, RotateCcw } from 'lucide-react'
import type { ReactNode } from 'react'
import { ComposedPagesDemo } from './composed-pages-demo'
import { RepositoryViewsDemo } from './repository-views-demo'
import './landing-stage.css'

export type StagePanel = 'views' | 'requests' | 'homes' | 'setup'

const chapters = [
  { id: 'views', label: 'Views', action: 'Replay tour', title: 'Choose what each contributor sees' },
  { id: 'requests', label: 'Request pages', action: 'Try a request', title: 'Test a change before you merge' },
  { id: 'homes', label: 'Repository homes', action: 'See a home', title: 'Make the repository home your own' },
  { id: 'setup', label: 'Set up', action: 'Set up Scope', title: 'Set up a repository' },
] as const satisfies readonly { id: StagePanel; label: string; action: string; title: string }[]

export function LandingStage({ panel, onPanel, setup }: {
  panel: StagePanel
  onPanel: (panel: StagePanel) => void
  setup: ReactNode
}) {
  const index = chapters.findIndex(item => item.id === panel)
  const previous = chapters[index - 1]
  const next = chapters[index + 1] ?? chapters[0]

  return (
    <section aria-label="Scope in practice" className="landing-stage" id="tour">
      {chapters.map(({ id, title }) => (
        <div className="landing-scene" hidden={panel !== id} key={id}>
          {id !== 'setup' && <h2>{title}</h2>}
          {id === 'views' && <RepositoryViewsDemo />}
          {id === 'requests' && <ComposedPagesDemo kind="request" />}
          {id === 'homes' && <ComposedPagesDemo kind="home" />}
          {id === 'setup' && setup}
        </div>
      ))}
      <nav aria-label="Tour" className="grid grid-cols-[.8fr_auto_1fr] sm:grid-cols-[1fr_auto_1fr] items-center text-sm font-medium">
        <button
          className="flex h-11 items-center gap-2 justify-self-start text-muted-foreground hover:text-foreground"
          onClick={() => previous ? onPanel(previous.id) : window.scrollTo({ top: 0 })}
          type="button"
        >
          {previous ? <ArrowLeft aria-hidden size={16} /> : <ArrowUp aria-hidden size={16} />}
          {previous ? 'Back' : 'Top'}
        </button>
        <div className="flex">
          {chapters.map(({ id, label }, i) => (
            <button
              aria-current={panel === id ? 'step' : undefined}
              aria-label={label}
              className="landing-step group relative grid h-11 w-7 place-items-center sm:w-12"
              data-done={i < index || undefined}
              key={id}
              onClick={() => onPanel(id)}
              type="button"
            >
              <span aria-hidden className="absolute bottom-full hidden rounded bg-foreground px-2 py-1 text-xs whitespace-nowrap text-background group-focus-visible:block group-hover:block">{label}</span>
            </button>
          ))}
        </div>
        <button
          className="group flex h-10 items-center gap-2 justify-self-end rounded-full bg-foreground px-4 text-background transition-opacity hover:opacity-85 max-sm:whitespace-nowrap max-sm:gap-1 max-sm:px-2.5 max-sm:text-xs"
          onClick={() => onPanel(next.id)}
          type="button"
        >
          <span>{next.action}</span>
          {next.id === 'views' ? <RotateCcw aria-hidden size={15} /> : <ArrowRight aria-hidden className="motion-safe:transition-transform group-hover:translate-x-0.5" size={16} />}
        </button>
      </nav>
    </section>
  )
}
