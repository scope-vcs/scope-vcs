import { Folder, LockKeyhole } from 'lucide-react'
import { useState } from 'react'
import { ExampleRequest, examples } from './example-request'

const folders = ['docs/', 'sdk/', 'web/', 'api/', 'jobs/']

export function RepositoryViewsDemo() {
  const [selected, setSelected] = useState(examples[0])
  return (
    <section aria-labelledby="example-views-title" className="grid gap-6 border-t border-border py-7 md:grid-cols-2 md:gap-8">
      <div>
        <h2 className="text-lg font-semibold tracking-tight" id="example-views-title">One Git repository, three views</h2>
        <div aria-label="Example views" className="mt-1 flex flex-wrap gap-x-5 text-sm" role="group">
          {examples.map(view => (
            <button
              aria-controls="example-folders example-request"
              aria-pressed={selected === view}
              className="min-h-11 border-b-2 border-transparent text-muted-foreground hover:text-foreground aria-pressed:border-success-strong aria-pressed:font-medium aria-pressed:text-success-strong"
              key={view.id}
              onClick={() => setSelected(view)}
              type="button"
            >
              {view.name}
            </button>
          ))}
        </div>
        <div className="mt-4 grid grid-cols-2 gap-5" id="example-folders">
          {[true, false].map(shared => {
            const Icon = shared ? Folder : LockKeyhole
            return (
              <div key={String(shared)}>
                <h3 className="mb-2 text-sm font-medium">{shared ? 'Shared' : 'Hidden'}</h3>
                <ul className={shared ? 'text-success-strong' : 'text-muted-foreground'}>
                  {folders.filter(folder => selected.folders.includes(folder) === shared).map(folder => (
                    <li className="flex items-center gap-2 py-1 font-mono text-sm" key={folder}>
                      <Icon aria-hidden className="size-4" />{folder}
                    </li>
                  ))}
                </ul>
              </div>
            )
          })}
        </div>
      </div>
      <div aria-live="polite" aria-atomic className="min-w-0">
        <ExampleRequest example={selected} key={selected.id} />
      </div>
    </section>
  )
}
