import type { RepoViews } from '@/api/repo-views'
import type { RepoListedFile, RepoParams } from '@/api/types'
import { PagedFileList } from '@/components/long-list'
import { cn } from '@/lib/utils'
import { Link } from '@tanstack/react-router'
import { ChevronRight, ExternalLink, Eye, File, Plus } from 'lucide-react'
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
    <div className="grid items-start gap-4 text-sm @2xl:grid-cols-[minmax(0,1fr)_minmax(0,1.2fr)]">
      <div className="grid gap-2" role="group" aria-label="Preview a view">
        {definitions.map(view => {
          const isActive = view.id === active.id
          const count = filesInView(files, views, view.id).length
          return (
            <button type="button" key={view.id} aria-pressed={isActive} onClick={() => setSelected(view.id)}
              className={cn('grid grid-cols-[1fr_auto_auto] items-center gap-x-2 gap-y-2 rounded-lg border px-3 py-3 text-left hover:border-foreground', isActive && 'border-success-border bg-success-soft')}>
              <span className="font-semibold">{view.name} view <span className="text-xs font-normal text-muted-foreground">· {view.id === views.anyone ? 'Anyone' : view.id === views.full ? 'Full access' : 'Invite only'}</span></span>
              <span className="text-xs tabular-nums">{count.toLocaleString()} {count === 1 ? 'file' : 'files'}</span>
              <ChevronRight aria-hidden className="size-4" />
              <span className="col-span-full flex flex-wrap items-center gap-1.5 text-xs">
                {included(view.id).map((zone, i) => (
                  <Fragment key={zone}>
                    {i > 0 && <Plus aria-hidden className="size-3 text-muted-foreground" />}
                    <span className="flex items-center gap-1 rounded border bg-background px-1.5 py-1 capitalize"><ZoneMark zone={zone} zones={zones} />{zone}</span>
                  </Fragment>
                ))}
              </span>
            </button>
          )
        })}
      </div>
      <section className="min-w-0 overflow-hidden rounded-lg border" aria-label={active.name + ' files'}>
        <h3 className="flex min-h-11 items-center gap-2 bg-secondary px-3 font-medium" aria-live="polite">
          <Eye aria-hidden className="size-4" />{active.name} view
        </h3>
        {shown.length ? <PagedFileList key={active.id} rows={shown} rowKey={file => file.path} rowClassName="flex min-h-10 items-center gap-2 border-t px-3 text-[13px]"
          className="max-h-[36svh] overflow-auto [--row-height:2.5rem]" renderRow={file => (
            <>
              <span title={file.label + ' zone'}><ZoneMark zone={file.label} zones={zones} /><span className="sr-only">{file.label} zone</span></span>
              {params ? <Link aria-label={'Open ' + file.path} className="flex min-h-10 min-w-0 flex-1 items-center gap-2 hover:underline" params={params} search={{ file: file.path }} preload={false} target="_blank" rel="noopener" to="/$owner/$repo/code">
                <code className="min-w-0 flex-1 whitespace-pre-wrap wrap-anywhere">{file.path}</code>
                <ExternalLink aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
              </Link> : <code className="min-w-0 wrap-anywhere">{file.path}</code>}
            </>
          )} /> : <p className="flex items-center gap-2 p-4 text-muted-foreground"><File className="size-4" />No files in this view</p>}
        {folders.length > 0 && <div className="flex max-h-24 flex-wrap items-center gap-2 overflow-y-auto border-t px-3 py-2 text-xs">
          <FutureFiles />{folders.map(([path]) => <code key={path}>{path.slice(0, -2)}</code>)}
        </div>}
      </section>
    </div>
  )
}
