import type { RepoViews } from '@/api/repo-views'
import type { RepoListedFile, RepoParams } from '@/api/types'
import { PagedFileList } from '@/components/long-list'
import { cn } from '@/lib/utils'
import { Link } from '@tanstack/react-router'
import { ExternalLink, File, Plus } from 'lucide-react'
import { Fragment, useState } from 'react'
import { FutureFiles, ZoneMark } from './file-choices'
import { filesInView, type Assignments } from './sharing'

export function ViewPreview({ files, params, paths, views, zones }: {
  files: RepoListedFile[]
  params?: RepoParams
  paths: Assignments
  views: RepoViews
  zones: string[]
}) {
  const definitions = [...views.definitions].sort((a, b) => Number(a.id === views.full) - Number(b.id === views.full))
  const [selected, setSelected] = useState<string>()
  const active = definitions.find(view => view.id === selected)
    ?? definitions.find(view => filesInView(files, views, view.id).length) ?? definitions[0]
  if (!active) return null
  const shown = filesInView(files, views, active.id)
  const included = (id: string) => {
    const visible = views.zonesOf(id)
    return visible === 'all' ? zones : zones.filter(zone => visible.includes(zone))
  }
  const folders = [...paths].filter(([path, zone]) => path.endsWith('/**') && included(active.id).includes(zone))
  return (
    <section className="min-w-0 overflow-hidden rounded-lg border bg-card text-sm" aria-label={active.name + ' files'}>
      <div className="grid auto-cols-[minmax(6rem,1fr)] grid-flow-col gap-1 overflow-x-auto border-b p-1" role="group" aria-label="Preview a view">
        {definitions.map(view => {
          const isActive = view.id === active.id
          return (
            <button type="button" key={view.id} aria-pressed={isActive} onClick={() => setSelected(view.id)} title={view.name}
              className={cn('min-h-14 rounded-md px-2 py-2 text-center text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring', isActive && 'bg-success-soft text-foreground hover:bg-success-soft')}>
              <span className="block truncate font-medium">{view.name} view</span>
              <span className={cn('block text-xs', isActive && 'text-success-strong')}>{view.id === views.anyone ? 'Anyone' : view.id === views.full ? 'Full access' : 'Invite only'}</span>
            </button>
          )
        })}
      </div>
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 px-4 pt-3 pb-2 text-xs text-muted-foreground" aria-live="polite">
        <span className="flex flex-wrap items-center gap-x-1.5 gap-y-1">
          {included(active.id).map((zone, i) => (
            <Fragment key={zone}>
              {i > 0 && <Plus aria-hidden className="size-3" />}
              <span className="flex items-center gap-1 capitalize"><ZoneMark zone={zone} zones={zones} />{zone}</span>
            </Fragment>
          ))}
        </span>
        <span className="tabular-nums">{shown.length.toLocaleString()} of {files.length.toLocaleString()} {files.length === 1 ? 'file' : 'files'}</span>
      </div>
      {shown.length ? <PagedFileList key={active.id} rows={shown} rowKey={file => file.path} rowClassName="flex min-h-10 items-center gap-2.5 px-4 text-[13px]"
        className="max-h-[36svh] overflow-auto [--row-height:2.5rem]" renderRow={file => (
          <>
            <span title={file.label + ' zone'}><ZoneMark zone={file.label} zones={zones} /><span className="sr-only">{file.label} zone</span></span>
            {params ? <Link aria-label={'Open ' + file.path} className="flex min-h-10 min-w-0 flex-1 items-center gap-2 hover:underline" params={params} search={{ file: file.path }} preload={false} target="_blank" rel="noopener" to="/$owner/$repo/code">
              <code className="min-w-0 flex-1 whitespace-pre-wrap wrap-anywhere">{file.path}</code>
              <ExternalLink aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
            </Link> : <code className="min-w-0 wrap-anywhere">{file.path}</code>}
          </>
        )} /> : <p className="flex items-center gap-2 px-4 pt-2 pb-4 text-muted-foreground"><File className="size-4" />No files in this view</p>}
      {folders.length > 0 && <div className="flex max-h-24 flex-wrap items-center gap-2 overflow-y-auto border-t px-4 py-2.5 text-xs">
        <FutureFiles />{folders.map(([path]) => <code key={path}>{path.slice(0, -2)}</code>)}
      </div>}
    </section>
  )
}
