import type { RepoParams } from '@/api/types'
import { DiffStatSummary } from '@/components/diff-stat'
import { RelativeTimestamp } from '@/components/timestamp'
import { diffStatWithChanges } from '@/lib/diff-stat'
import { cn } from '@/lib/utils'
import { Link } from '@tanstack/react-router'
import { CornerDownLeft, Eye, File, GitBranch, GitPullRequest, History, MessageCircleQuestion, type LucideIcon } from 'lucide-react'
import type { ReactNode } from 'react'
import { historyEntryKindLabel } from '../history/history-row-labels'
import type { RepositoryVersionSearch } from '../repo-detail/repository-version'
import { requestBacklogSource } from '../requests/backlog/request-backlog-model'
import { actorHandle } from '../requests/detail/request-actor'
import { isCodeUpdate, type RepositorySearchRow } from './repository-search-model'

export function SearchRow({
  active, best, switchVersion, file, id, onNavigate, onPoint, params, query, row, version,
}: {
  active: boolean
  best: boolean
  switchVersion: boolean
  file: string | undefined
  id: string
  onNavigate: () => void
  onPoint: () => void
  params: RepoParams
  query: string
  row: RepositorySearchRow
  version: RepositoryVersionSearch
}) {
  const shared = {
    'aria-selected': active,
    className: cn(
      'grid grid-cols-[1rem_minmax(0,1fr)_auto] items-start gap-x-2.5 rounded-[7px] px-2.5 py-2.5 text-[13px] leading-[18px] sm:px-3 sm:py-[7px]',
      best && 'grid-cols-[18px_minmax(0,1fr)_auto] gap-x-3 sm:py-3',
      active && 'bg-muted',
    ),
    id,
    onClick: onNavigate,
    onMouseDown: (event: { preventDefault: () => void }) => event.preventDefault(),
    onMouseMove: onPoint,
    role: 'option',
    tabIndex: -1,
  }

  function body(Icon: LucideIcon, title: ReactNode, sub: ReactNode, meta?: ReactNode) {
    return (
      <>
        <Icon aria-hidden className={cn('mt-0.5 size-4 text-muted-foreground', best && 'size-[18px] text-success')} />
        <span className={cn(
          'min-w-0 font-medium wrap-anywhere',
          best ? 'text-[15px] leading-[22px] font-semibold' : row.kind !== 'file' && 'line-clamp-2 sm:block sm:truncate',
          row.kind === 'file' && (best ? 'font-mono text-sm font-medium' : 'font-mono text-xs leading-[18px] font-normal'),
        )}>{title}</span>
        <span className="hidden items-center gap-2 text-xs text-muted-foreground tabular-nums sm:flex">
          {meta}
          <CornerDownLeft aria-hidden className={cn('size-4', !active && 'invisible')} />
        </span>
        {sub && <span className={cn('col-start-2 col-end-4 min-w-0 text-xs text-muted-foreground', best ? 'mt-0.5 wrap-anywhere' : 'truncate')}>{sub}</span>}
      </>
    )
  }

  if (row.kind === 'main') {
    return (
      <Link {...shared} params={params} search={{ file }} to="/$owner/$repo/code">
        {body(GitBranch, highlight('main', query), 'Latest code on main')}
      </Link>
    )
  }
  if (row.kind === 'file') {
    const start = row.path.lastIndexOf('/') + 1
    const directory = row.path.slice(0, start)
    const source = version.request ? 'in this request' : version.update ? 'at this update' : 'on main'
    return (
      <Link {...shared} aria-label={row.path} params={params} search={{ ...version, file: row.path }} to="/$owner/$repo/code">
        {body(File, (
          <>
            {!best && <span className="text-muted-foreground">{highlight(directory, query)}</span>}
            {highlight(row.path.slice(start), query)}
          </>
        ), best && <span className="font-mono">{highlight(directory || '/', query)}</span>, best && `File ${source}`)}
      </Link>
    )
  }
  if (row.kind === 'request') {
    const { author, request } = row.item
    const changes = diffStatWithChanges(request.diff_stat)
    const content = body(
      request.change ? GitPullRequest : MessageCircleQuestion,
      highlight(request.title, query),
      <>
        <span className="font-mono">{highlight(request.handle, query.replace(/\s+/g, '-'))}</span>
        {' · '}{actorHandle(author)} · {request.state}
        <span className="max-sm:hidden"> · <RelativeTimestamp value={request.updated_at_unix} /></span>
      </>,
      changes && <DiffStatSummary detail={best ? 'exact' : 'lines'} stat={changes} />,
    )
    return switchVersion && request.change ? (
      <Link {...shared} params={params} search={{ file, request: request.id }} to="/$owner/$repo/code">
        {content}
      </Link>
    ) : (
      <Link {...shared} params={{ ...params, requestId: request.id }} preload={false} to="/$owner/$repo/requests/$requestId">
        {content}
      </Link>
    )
  }
  if (row.kind === 'ask') {
    const { item } = row
    return (
      <Link {...shared} params={{ ...params, requestId: item.id }} preload={false} to="/$owner/$repo/requests/$requestId">
        {body(MessageCircleQuestion, highlight(item.title, query), (
          <>
            {highlight(requestBacklogSource(item), query)}
            {item.worker ? ` · working: ${item.worker.handle}` : ''}
          </>
        ), 'Ask')}
      </Link>
    )
  }
  const { entry } = row
  const [firstLine = ''] = entry.message.split('\n', 1)
  const title = firstLine === '' ? 'Repository updated' : firstLine
  const content = body(isCodeUpdate(entry) ? History : Eye, highlight(title, query), (
    <>
      {historyEntryKindLabel(entry.kind)}
      {entry.author ? ` · ${entry.author}` : ''}
      {entry.occurred_at_unix !== null && <> · <RelativeTimestamp value={entry.occurred_at_unix} /></>}
    </>
  ))
  return switchVersion && isCodeUpdate(entry) ? (
    <Link {...shared} params={params} search={{ file, update: entry.source_id }} to="/$owner/$repo/code">
      {content}
    </Link>
  ) : (
    <Link {...shared} params={{ ...params, entryId: entry.source_id }} search={{}} to="/$owner/$repo/updates/$entryId">
      {content}
    </Link>
  )
}

function highlight(text: string, query: string) {
  const start = query ? text.toLowerCase().indexOf(query.toLowerCase()) : -1
  if (start < 0) return text
  const end = start + query.length
  return <>{text.slice(0, start)}<mark className="bg-transparent text-success-strong">{text.slice(start, end)}</mark>{text.slice(end)}</>
}
