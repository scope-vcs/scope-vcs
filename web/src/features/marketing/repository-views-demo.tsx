import { Check, Folder, LockKeyhole } from 'lucide-react'
import { useState } from 'react'
import { ExampleRequest, examples } from './example-request'

const folders = ['docs/', 'sdk/', 'web/', 'api/', 'jobs/']

export function RepositoryViewsDemo() {
  const [selected, setSelected] = useState(examples[0])
  return (
    <section aria-labelledby="example-views-title" className="grid gap-8 border-t border-border py-8 md:grid-cols-2 md:py-12 lg:gap-20">
      <div>
        <h2 className="text-xl font-semibold tracking-tight sm:text-2xl" id="example-views-title">One Git repository, three views</h2>
        <p className="mt-2 text-sm text-muted-foreground">Pick a view to see its example request.</p>
        <div
          aria-label="Example views"
          className="mt-5 grid grid-cols-[.8fr_repeat(3,1fr)] text-xs sm:text-[13px]"
          id="example-folders"
          role="group"
        >
          <div>
            <div className="flex h-11 items-center text-muted-foreground">Folder</div>
            {folders.map(folder => (
              <div className="flex h-8 items-center gap-2 font-mono sm:h-9 sm:text-sm" key={folder}>
                <Folder aria-hidden className="size-4 text-muted-foreground max-sm:hidden" />{folder}
              </div>
            ))}
          </div>
          {examples.map(view => (
            <button
              aria-controls="example-request"
              aria-describedby={`${view.id}-access`}
              aria-label={view.name}
              aria-pressed={selected === view}
              className="group min-w-0 text-muted-foreground transition-colors hover:bg-muted hover:text-foreground aria-pressed:bg-success-soft aria-pressed:text-success-strong"
              key={view.id}
              onClick={() => setSelected(view)}
              type="button"
            >
              <span className="flex h-11 items-center justify-center border-t-2 border-transparent font-medium group-aria-pressed:border-success group-aria-pressed:font-semibold">
                {view.name}
              </span>
              {folders.map(folder => (
                <span className="flex h-8 items-center justify-center sm:h-9" key={folder}>
                  {view.folders.includes(folder)
                    ? <Check aria-hidden className="size-4 text-success-strong" strokeWidth={2.5} />
                    : <LockKeyhole aria-hidden className="size-3.5 text-muted-foreground" />}
                </span>
              ))}
              <span className="sr-only" id={`${view.id}-access`}>
                Shares {view.folders.join(', ')}. Hides {folders.filter(folder => !view.folders.includes(folder)).join(', ')}.
              </span>
            </button>
          ))}
        </div>
        <div className="mt-3 flex items-center gap-2 text-xs text-muted-foreground">
          <Check aria-hidden className="size-4 text-success-strong" /> Shared
          <LockKeyhole aria-hidden className="ml-3 size-3.5" /> Hidden
        </div>
      </div>
      <div aria-live="polite" aria-atomic className="min-w-0">
        <ExampleRequest example={selected} key={selected.id} />
      </div>
    </section>
  )
}
