import { lineBlocks } from '../lib/line-blocks'
import { layOutSkippedWhenIdle } from '../lib/skipped-layout'
import { cn } from '../lib/utils'
import { useLayoutEffect, useRef, type ReactNode } from 'react'

const BLOCK_ROWS = 100

export function LongList<Row>({ className, label, renderRow, rowClassName, rowKey, rows }: {
  className: string
  label?: string
  renderRow: (row: Row) => ReactNode
  rowClassName: string
  rowKey: (row: Row) => string
  rows: readonly Row[]
}) {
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
