import { Check, FileText, Folder, GitBranch, LockKeyhole } from 'lucide-react'
import { useEffect, useState, type CSSProperties, type ReactNode } from 'react'
import { ExampleRequest, examples, repository, type Example } from './example-request'

export function RepositoryViewsDemo() {
  const [selected, setSelected] = useState<Example>(examples[0])
  const [redacted, setRedacted] = useState(false)
  useEffect(() => {
    const timer = window.setTimeout(() => setRedacted(true), 450)
    return () => window.clearTimeout(timer)
  }, [])

  return (
    <div className="grid items-start gap-10 lg:grid-cols-[minmax(0,1fr)_minmax(0,1fr)] lg:gap-16">
      <div className="landing-window overflow-hidden rounded-lg border border-border bg-card">
        <div
          aria-label="Example views"
          className="grid grid-cols-3 border-b border-border"
          id="example-folders"
          role="group"
        >
          {examples.map(view => (
            <button
              aria-controls="example-request"
              aria-describedby={`${view.id}-access`}
              aria-pressed={selected === view}
              className="relative min-w-0 px-3 py-3 text-left text-muted-foreground transition-colors not-last:border-r not-last:border-border hover:bg-secondary hover:text-foreground aria-pressed:text-foreground sm:px-4"
              key={view.id}
              onClick={() => {
                setSelected(view)
                setRedacted(true)
              }}
              type="button"
            >
              <span className="block truncate text-sm font-medium">{view.name}</span>
              <span className="block truncate text-xs text-muted-foreground max-sm:hidden">{view.person}</span>
              <span aria-hidden className="landing-tab-indicator" />
              <span className="sr-only" id={`${view.id}-access`}>
                Shares {view.folders.join(', ')}. Hides {repository.filter(({ folder }) => !view.folders.includes(folder)).map(({ folder }) => folder).join(', ')}.
              </span>
            </button>
          ))}
        </div>
        <div className="flex items-center gap-2 px-4 pt-4 pb-2 font-mono text-xs text-muted-foreground">
          <span className="text-foreground">acme/platform</span>
          <GitBranch aria-hidden className="ml-1 size-3.5" />main
        </div>
        <RepositoryTree example={selected} redacted={redacted} />
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1 border-t border-border px-4 py-3 text-xs text-muted-foreground">
          <span className="mr-auto font-medium text-foreground tabular-nums">
            {selected.folders.length} of {repository.length} folders shared
          </span>
          <span className="flex items-center gap-1.5"><Check aria-hidden className="size-3.5 text-success-strong" strokeWidth={2.5} /> Shared</span>
          <span className="flex items-center gap-1.5"><LockKeyhole aria-hidden className="size-3.5" /> Hidden</span>
          <span className="flex items-center gap-1.5 max-lg:hidden"><span aria-hidden className="font-mono font-semibold text-success-strong">M</span> Changed</span>
        </div>
      </div>
      <div aria-atomic aria-live="polite" className="min-w-0 lg:self-center">
        <ExampleRequest example={selected} key={selected.id} />
      </div>
    </div>
  )
}

function RepositoryTree({ example, redacted }: { example: Example; redacted: boolean }) {
  const changed = new Set<string>(example.changed)
  let row = 0
  return (
    <ul aria-label={`Files in the ${example.name} view`} className="px-2 pb-3 font-mono text-[13px] leading-none">
      {repository.map(({ folder, files }) => {
        const hidden = redacted && !example.folders.includes(folder)
        return (
          <li key={folder}>
            <TreeRow hidden={hidden} index={row++}>
              <Folder aria-hidden className="size-4 shrink-0 text-muted-foreground" />
              <span className="landing-redact">{folder}</span>
              {hidden && <span className="sr-only">, hidden from this view</span>}
              <span className="ml-auto flex w-4 justify-center">
                {hidden
                  ? <LockKeyhole aria-hidden className="size-3.5 text-muted-foreground" />
                  : <Check aria-hidden className="size-4 text-success-strong" strokeWidth={2.5} />}
              </span>
            </TreeRow>
            <ul aria-hidden={hidden || undefined} className="max-lg:hidden">
              {files.map(file => {
                const isChanged = !hidden && changed.has(`${folder}${file}`)
                return (
                  <li key={file}>
                    <TreeRow changed={isChanged} hidden={hidden} index={row++} nested>
                      <FileText aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
                      <span className="landing-redact">{file}</span>
                      {isChanged && <span className="ml-auto flex w-4 justify-center font-semibold text-success-strong"><span aria-hidden>M</span><span className="sr-only">, changed in this request</span></span>}
                    </TreeRow>
                  </li>
                )
              })}
            </ul>
          </li>
        )
      })}
    </ul>
  )
}

function TreeRow({ changed, children, hidden, index, nested }: {
  changed?: boolean
  children: ReactNode
  hidden: boolean
  index: number
  nested?: boolean
}) {
  return (
    <div
      className="landing-row flex h-(--landing-row) items-center gap-2.5 rounded-sm px-2 data-changed:bg-success-soft data-changed:text-success-strong data-nested:pl-8"
      data-changed={changed ? true : undefined}
      data-hidden={hidden || undefined}
      data-nested={nested ? true : undefined}
      style={{ '--row': index } as CSSProperties}
    >
      {children}
    </div>
  )
}
