import { Check, ChevronRight, Folder } from 'lucide-react'
import { useState } from 'react'
import { ExampleRequest, examples } from './example-request'

const folders = ['docs/', 'sdk/', 'web/', 'api/', 'jobs/']

const bundles = examples.map(({ folders: included }, view) => {
  const end = (view + 0.5) * 100 / examples.length
  return included.map(folder => {
    const start = (folders.indexOf(folder) + 0.5) * 100 / folders.length
    return Array.from({ length: 9 }, (_, index) => {
      const offset = index - 4
      const y = start + offset * 0.44
      return `M0 ${y} C36 ${y} 58 ${end + offset * 1.93} 100 ${end + offset * 0.42}`
    }).join(' ')
  }).join(' ')
})

export function RepositoryViewsDemo() {
  const [selected, setSelected] = useState(examples[0])
  return (
    <section aria-label="Example repository views">
      <div className="view-demo">
        <div className="view-label col-span-2" id="repository-label">Your repository</div>
        <div className="view-label" id="views-label">Example views</div>
        <ul aria-labelledby="repository-label" className="grid auto-rows-fr">
          {folders.map(folder => (
            <li className={selected.folders.includes(folder) ? '[&_svg]:text-success-strong' : 'text-muted-foreground'} key={folder}>
              <Folder aria-hidden />{folder}
            </li>
          ))}
        </ul>
        <svg
          aria-hidden
          className="h-full w-full px-[8%]"
          fill="none"
          preserveAspectRatio="none"
          viewBox="0 0 100 100"
        >
          {examples.map((view, index) => (
            <path
              d={bundles[index]}
              key={view.id}
              opacity={selected === view ? 0.8 : 0.18}
              stroke={selected === view ? 'var(--success-strong)' : 'var(--muted-foreground)'}
              strokeWidth=".85"
              vectorEffect="non-scaling-stroke"
            />
          ))}
        </svg>
        <div aria-labelledby="views-label" className="grid grid-rows-3" role="group">
          {examples.map(view => (
            <button
              aria-controls="example-request"
              aria-pressed={selected === view}
              className="view-choice"
              key={view.id}
              onClick={() => setSelected(view)}
              type="button"
            >
              <span>
                {view.name}
                <small>{view.topic}</small>
              </span>
              <span className="sr-only">Includes {view.folders.join(', ')}</span>
              {selected === view ? <Check aria-hidden /> : <ChevronRight aria-hidden />}
            </button>
          ))}
        </div>
      </div>
      <div aria-live="polite" aria-atomic>
        <ExampleRequest example={selected} key={selected.id} />
      </div>
    </section>
  )
}
