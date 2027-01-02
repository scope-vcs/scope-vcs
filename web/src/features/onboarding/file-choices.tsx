import type { RepoListedFile } from '@/api/types'
import { buildFileSystemTree, type FileSystemTreeNode } from '@/components/file-system-tree-model'
import { cn } from '@/lib/utils'
import { Check, ChevronDown, ChevronRight, Download, Eye, File, FilePlus2, Folder, Globe, Layers, LockKeyhole, UsersRound } from 'lucide-react'
import { useMemo, useState, type ReactNode } from 'react'
import { assignZone, selectablePaths, setupOrder, zoneOf, type Assignments } from './sharing'

const steps = [
  { name: 'Import', icon: Download },
  { name: 'Zones', icon: Layers },
  { name: 'Views', icon: Eye },
]

export function SetupSteps({ step, importing }: { step: number; importing?: boolean }) {
  return (
    <ol className="mb-8 flex items-center gap-2 text-[13px] font-medium text-muted-foreground">
      {steps.map(({ name, icon }, index) => {
        const current = index + 1 === step
        const done = index + 1 < step && !importing
        const Icon = done ? Check : icon
        return (
          <li key={name} aria-current={current ? 'step' : undefined} className={cn(
            'flex items-center gap-2 whitespace-nowrap not-last:flex-1 not-last:after:h-px not-last:after:flex-1 not-last:after:bg-border',
            current && 'text-foreground',
            done && 'not-last:after:bg-success-border',
          )}>
            <span className={cn('grid size-8 shrink-0 place-items-center rounded-full border',
              current && 'border-foreground bg-foreground text-background',
              done && 'border-success-border bg-success-soft text-success-strong')}>
              <Icon aria-hidden className="size-4" />
            </span>
            {name}{done && <span className="sr-only">, done</span>}
          </li>
        )
      })}
    </ol>
  )
}

export function FutureFiles() {
  return (
    <span className="inline-flex items-center gap-1 font-sans text-xs whitespace-nowrap text-success-strong">
      <FilePlus2 aria-hidden className="size-3.5" />Future files too
    </span>
  )
}

export function ZoneMark({ zone, zones }: { zone: string; zones: string[] }) {
  const Icon = zone === zones[0] ? Globe : zone === zones.at(-1) ? LockKeyhole : UsersRound
  return <Icon aria-hidden className="size-4 shrink-0" />
}

type ChoiceProps = {
  files: RepoListedFile[]
  roots?: string[]
  zones: string[]
  paths: Assignments
  onChange: (paths: Assignments) => void
}

function importTree(roots: string[]): FileSystemTreeNode[] {
  return roots.map(key => {
    const path = key.replace(/\/\*\*$/, '')
    const node = { key, name: path.slice(1), path }
    return key.endsWith('/**')
      ? { ...node, type: 'folder', children: [], files: [] }
      : { ...node, type: 'file', file: { path, label: 'private' } }
  })
}

export function FileChoices({ files, roots, paths, zones, onChange }: ChoiceProps) {
  const tree = useMemo(() => roots ? importTree(roots) : buildFileSystemTree(files).children
    .sort((a, b) => a.type === b.type ? setupOrder(a.path, b.path) : Number(a.type === 'file') - Number(b.type === 'file')), [files, roots])
  const valid = useMemo(() => roots ? new Set(roots) : selectablePaths(files), [files, roots])
  const [limits, setLimits] = useState(new Map<string, number>())
  const [open, setOpen] = useState(new Set<string>())
  const fallback = zones.at(-1) ?? 'private'
  const assignedZone = (file: RepoListedFile) => valid.has(file.path) ? zoneOf(paths, file.path, fallback) : file.label
  const counts = new Map<string, number>()
  for (const file of files) {
    const zone = assignedZone(file)
    counts.set(zone, (counts.get(zone) ?? 0) + 1)
  }
  const column = 'w-12 shrink-0 sm:w-20'
  const largeCounts = [...counts.values()].some(count => count >= 1000)
  function rows(nodes: FileSystemTreeNode[], level = 0, parent = '/'): ReactNode {
    const limit = limits.get(parent) ?? 100
    return <>{nodes.slice(0, limit).map(node => {
      const folder = node.type === 'folder'
      const expandable = folder && !roots
      const path = folder ? node.path + '/**' : node.file.path
      const expanded = open.has(path)
      const assigned = zoneOf(paths, path, fallback)
      const mixed = folder && node.files.some(file => assignedZone(file) !== assigned)
      const Icon = folder ? Folder : File
      return (
        <li key={node.key}>
          <div className="flex min-h-12 items-center border-t pr-1 hover:bg-muted" style={{ paddingLeft: 4 + Math.min(level, 4) * 10 }}>
            <button aria-label={expandable ? `${expanded ? 'Collapse' : 'Expand'} ${node.path}` : undefined} aria-expanded={expandable ? expanded : undefined}
              type="button" disabled={!expandable} className="flex min-h-11 min-w-0 flex-1 items-center gap-1.5 pr-1 text-left text-[13px] enabled:cursor-pointer enabled:hover:underline disabled:cursor-default"
              onClick={() => {
                const next = new Set(open)
                if (expanded) next.delete(path)
                else next.add(path)
                setOpen(next)
              }}>
              {expandable ? (expanded ? <ChevronDown className="size-4 shrink-0" /> : <ChevronRight className="size-4 shrink-0" />) : <span className="sm:w-4" />}
              <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
              <span className="flex min-w-0 flex-1 flex-wrap items-center gap-x-3 py-1.5">
                <code className="whitespace-pre-wrap wrap-anywhere">{node.name}{folder && '/'}</code>
                {mixed && <span className="text-xs text-muted-foreground">Mixed</span>}
                {folder && paths.has(path) && <FutureFiles />}
              </span>
            </button>
            {valid.has(path) ? zones.map((zone, i) => (
              <label key={zone} className={cn(column, 'relative grid min-h-11 cursor-pointer place-items-center')} title={zone + ' zone'}>
                <input className="peer absolute inset-0 size-full cursor-pointer opacity-0" type="radio" name={path}
                  aria-label={path + ' → ' + zone} checked={!mixed && assigned === zone}
                  onChange={() => onChange(assignZone(paths, path, zone, fallback, files))} />
                <span className={cn('grid h-8 w-10 place-items-center rounded-md text-muted-foreground/55 peer-hover:bg-accent peer-hover:text-foreground peer-focus-visible:outline-2 peer-focus-visible:outline-ring',
                  i === 0 ? 'peer-checked:bg-success-soft peer-checked:text-success-strong'
                    : zone === fallback ? 'peer-checked:bg-input peer-checked:text-foreground' : 'peer-checked:bg-blue-500/15 peer-checked:text-blue-600 dark:peer-checked:text-blue-300')}>
                  {!mixed && assigned === zone ? <ZoneMark zone={zone} zones={zones} /> : <span aria-hidden className="size-3.5 rounded-full border border-current" />}
                </span>
              </label>
            )) : <span className="px-2 text-xs text-muted-foreground">Use advanced rules</span>}
          </div>
          {folder && expanded && <ul>{rows(node.children, level + 1, path)}</ul>}
        </li>
      )
    })}
      {nodes.length > limit && <li className="border-t">
        <button type="button" className="min-h-11 w-full text-sm hover:bg-muted" onClick={() => setLimits(prev => new Map(prev).set(parent, limit + 100))}>
          Show {Math.min(100, nodes.length - limit)} more · {(nodes.length - limit).toLocaleString()} left
        </button>
      </li>}
    </>
  }
  return (
    <div className="max-h-[55svh] min-w-0 overflow-auto rounded-lg border">
      <div className="sticky top-0 z-10 flex min-h-14 items-center bg-secondary pr-1 pl-3 text-xs font-medium">
        <span className="flex min-w-0 flex-1 flex-wrap items-center gap-x-4">Files
          <button type="button" className="min-h-8 text-muted-foreground hover:underline disabled:hidden" disabled={!paths.size} onClick={() => onChange(new Map())}>All private</button>
        </span>
        {zones.map(zone => <span key={zone} className={cn(column, 'grid justify-items-center gap-1 capitalize')} aria-live="polite">
          <span className={cn('flex items-center gap-1.5 whitespace-nowrap tabular-nums', largeCounts && 'max-sm:flex-col max-sm:gap-0.5')}><ZoneMark zone={zone} zones={zones} />{!roots && (counts.get(zone) ?? 0).toLocaleString()}</span>{zone}
        </span>)}
      </div>
      <ul aria-label="File zones">{rows(tree)}</ul>
    </div>
  )
}
