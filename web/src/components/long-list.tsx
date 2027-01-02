import { lineBlocks } from '../lib/line-blocks'
import { layOutSkippedWhenIdle } from '../lib/skipped-layout'
import { cn } from '../lib/utils'
import { ChevronLeft, ChevronRight } from 'lucide-react'
import { useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { FILE_PAGE_SIZE, filePage } from './file-page'
import { Button } from './ui/button'
import { Input } from './ui/input'

const BLOCK_ROWS = 100

type ListProps<Row> = {
  className: string
  label?: string
  renderRow: (row: Row) => ReactNode
  rowClassName: string
  rowKey: (row: Row) => string
  rows: readonly Row[]
}

export function PagedFileList<Row extends { path: string }>(props: ListProps<Row>) {
  const [query, setQuery] = useState('')
  const [offset, setOffset] = useState(0)
  if (props.rows.length <= FILE_PAGE_SIZE) return <LongList {...props} />
  const page = filePage(props.rows, query, offset)
  return (
    <>
      <div className="flex flex-wrap items-center gap-2 border-y p-2">
        <Input className="h-9 min-w-28 flex-1" type="search" placeholder="Find a file" aria-label="Find a file by path"
          value={query} onChange={event => { setQuery(event.target.value); setOffset(0) }} />
        <div className="ml-auto flex items-center gap-1">
          <span className="text-xs whitespace-nowrap text-muted-foreground tabular-nums" role="status">
            {page.total ? `${(page.start + 1).toLocaleString()}–${page.end.toLocaleString()} of ${page.total.toLocaleString()}` : 'No matches'}
          </span>
          {page.total > FILE_PAGE_SIZE && <>
            <Button size="icon-sm" variant="ghost" type="button" disabled={!page.start} aria-label="Previous files" onClick={() => setOffset(page.start - FILE_PAGE_SIZE)}><ChevronLeft /></Button>
            <Button size="icon-sm" variant="ghost" type="button" disabled={page.end === page.total} aria-label="Next files" onClick={() => setOffset(page.end)}><ChevronRight /></Button>
          </>}
        </div>
      </div>
      <LongList {...props} key={JSON.stringify([query, page.start])} rows={page.rows} />
    </>
  )
}

export function LongList<Row>({ className, label, renderRow, rowClassName, rowKey, rows }: ListProps<Row>) {
  const listRef = useRef<HTMLDivElement>(null)
  const blocks = lineBlocks(rows, BLOCK_ROWS)
  const long = blocks.length > 1

  useLayoutEffect(() => {
    if (!listRef.current || rows.length <= BLOCK_ROWS) return
    const skipped = ([...listRef.current.children] as HTMLElement[])
      .filter((block) => block.style.contentVisibility !== 'visible')
    return layOutSkippedWhenIdle(skipped)
  }, [rows])

  return (
    <div aria-label={label} className={cn('divide-y divide-border', className)} ref={listRef} role="list">
      {blocks.map(({ lines: [first, ...rest] }) => first && (
        <div
          className={cn('divide-y divide-border', long && '[content-visibility:auto]')}
          key={rowKey(first)}
          role="presentation"
          style={long ? { containIntrinsicBlockSize: `auto calc(${rest.length + 1} * var(--row-height))` } : undefined}
        >
          {[first, ...rest].map((row) => (
            <div className={rowClassName} key={rowKey(row)} role="listitem">{renderRow(row)}</div>
          ))}
        </div>
      ))}
    </div>
  )
}
