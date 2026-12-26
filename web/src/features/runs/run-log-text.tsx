import { lineBlocks } from '@/lib/line-blocks'
import { cn } from '@/lib/utils'
import { clsx } from 'clsx'
import { ChevronRight } from 'lucide-react'
import { codeLineStyle } from '@/components/code-lines'
import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from 'react'
import { flushSync } from 'react-dom'
import type { AnsiTone, LogStyle } from './run-log-ansi'
import { lineByNumber, visibleLogLines, type LogLine } from './run-log-lines'
import { logLinePieces, type LogMatch } from './run-log-search'
import { logTextRows, type LogColumns } from './run-log-rows'
import { useLogColumns, useReadingPlace, verticalScroller } from './run-log-layout'

const LOG_BLOCK_LINES = 200
const NO_MATCHES: readonly LogMatch[] = []
const INHERITED_WRAP_CLASS = 'whitespace-pre-wrap break-words [overflow-wrap:anywhere]'

const TONE_CLASS: Record<AnsiTone, string> = {
  black: 'text-muted-foreground',
  red: 'text-danger-strong',
  green: 'text-success-strong',
  yellow: 'text-warning-strong',
  blue: 'text-info-strong',
  magenta: 'text-log-magenta',
  cyan: 'text-log-cyan',
  white: 'text-foreground',
}

const KIND_ROW_CLASS: Record<LogLine['kind'], string> = {
  output: '',
  command: 'text-info-strong',
  error: 'bg-danger-soft text-danger-strong shadow-[inset_2px_0_0_var(--color-danger)]',
  warning: 'bg-warning-soft text-warning-strong shadow-[inset_2px_0_0_var(--color-warning)]',
  group: 'text-muted-foreground [&>*]:py-[calc(var(--log-group-padding)/2)]',
}

export type RunLogFocus = { line: number }

type RunLogTextProps = {
  currentMatch: LogMatch | null
  empty: ReactNode
  focus: RunLogFocus | null
  lineId: (line: LogLine) => string
  lines: readonly LogLine[]
  markedLine: number | null
  matches: ReadonlyMap<number, readonly LogMatch[]>
  onLinkLine: (line: LogLine) => void
  times: boolean
  wrap: boolean
}

export function RunLogText({
  currentMatch,
  empty,
  focus,
  lineId,
  lines,
  markedLine,
  matches,
  onLinkLine,
  times,
  wrap,
}: RunLogTextProps) {
  const containerRef = useRef<HTMLDivElement>(null)
  const [openGroups, setOpenGroups] = useState<ReadonlySet<number>>(() => new Set())
  const [printing, setPrinting] = useState(false)
  const forced = [currentMatch?.line, focus?.line, markedLine]
    .map((number) => (number === undefined || number === null ? null : lineByNumber(lines, number)?.group ?? null))
    .filter((group): group is number => group !== null)
  const forcedKey = forced.join(',')
  const shownGroups = useMemo(
    () => forcedKey ? new Set([...openGroups, ...forcedKey.split(',').map(Number)]) : openGroups,
    [forcedKey, openGroups],
  )
  const blocks = useMemo(() => lineBlocks(visibleLogLines(lines, shownGroups), LOG_BLOCK_LINES), [lines, shownGroups])
  const eagerLines = [currentMatch?.line, focus?.line, markedLine]
  const holdsEagerLine = (index: number) => blocks[index]?.lines.some((line) => eagerLines.includes(line.number)) ?? false
  const focusHere = focus !== null && lineByNumber(lines, focus.line) !== null
  const gutter = String(lines.at(-1)?.number ?? 1).length + 3
  const { columns, ruler } = useLogColumns({ gutter, rowClass: rowGridClass(times), wrap })
  const heights = useMemo(
    () => blocks.map((block) => logHeight(block.lines, shownGroups, columns)),
    [blocks, columns, shownGroups],
  )
  useReadingPlace(containerRef, heights)

  useLayoutEffect(() => {
    if (!focus) return
    const line = containerRef.current?.querySelector<HTMLElement>(`[data-line="${focus.line}"]`)
    if (!line) return
    const frame = requestAnimationFrame(() => centerInScroller(line))
    return () => cancelAnimationFrame(frame)
  }, [focus])

  useEffect(() => {
    const updateMarksBeforePrint = () => flushSync(() => setPrinting(true))
    const onPrinted = () => setPrinting(false)
    window.addEventListener('beforeprint', updateMarksBeforePrint)
    window.addEventListener('afterprint', onPrinted)
    return () => {
      window.removeEventListener('beforeprint', updateMarksBeforePrint)
      window.removeEventListener('afterprint', onPrinted)
    }
  }, [])

  const toggleGroup = useCallback((group: number) => {
    setOpenGroups((current) => {
      const next = new Set(current)
      if (!next.delete(group)) next.add(group)
      return next
    })
  }, [])

  if (lines.length === 0) {
    return <p className="px-4 py-1 font-sans text-xs text-muted-foreground">{empty}</p>
  }
  return (
    <div
      className={cn('overflow-x-auto py-1 font-mono text-xs leading-5 text-foreground [--log-group-padding:0rem] pointer-coarse:[--log-group-padding:1.5rem]', wrap ? INHERITED_WRAP_CLASS : 'whitespace-pre')}
      ref={containerRef}
      style={{ '--log-gutter': `${gutter}ch` } as CSSProperties}
    >
      {ruler}
      {blocks.map((block, index) => (
        <LogBlock
          currentMatch={currentMatch}
          eager={(index === 0 && !focusHere) || holdsEagerLine(index)}
          height={heights[index] ?? ''}
          key={block.start}
          lineId={lineId}
          lines={block.lines}
          markedLine={markedLine}
          matches={matches}
          marksCanWait={!printing && !holdsEagerLine(index - 1) && !holdsEagerLine(index + 1)}
          onLinkLine={onLinkLine}
          onToggleGroup={toggleGroup}
          openGroups={shownGroups}
          times={times}
          wrap={wrap}
        />
      ))}
    </div>
  )
}

type LogRowsProps = Omit<RunLogTextProps, 'empty' | 'focus' | 'wrap'> & {
  onToggleGroup: (group: number) => void
  openGroups: ReadonlySet<number>
}

type LogBlockProps = LogRowsProps & { eager: boolean; height: string; marksCanWait: boolean; wrap: boolean }

function LogBlock({ eager, height, marksCanWait, wrap, ...rowsProps }: LogBlockProps) {
  const blockRef = useRef<HTMLDivElement>(null)
  const [reached, setReached] = useState(eager)
  const [skipped, setSkipped] = useState(false)
  if (eager && !reached) setReached(true)

  useEffect(() => {
    const block = blockRef.current
    if (!block) return
    if (!('oncontentvisibilityautostatechange' in block)) {
      setReached(true)
      return
    }
    const onState = (event: Event) => {
      const next = (event as Event & { skipped: boolean }).skipped
      setSkipped(next)
      if (!next) setReached(true)
    }
    block.addEventListener('contentvisibilityautostatechange', onState)
    return () => block.removeEventListener('contentvisibilityautostatechange', onState)
  }, [])

  useEffect(() => {
    if (!reached || !skipped) return
    const updateMarksBeforePaint = () => {
      const box = blockRef.current?.getBoundingClientRect()
      if (box && box.top < window.innerHeight && box.bottom > 0) flushSync(() => setSkipped(false))
    }
    document.addEventListener('scroll', updateMarksBeforePaint, { capture: true, passive: true })
    return () => document.removeEventListener('scroll', updateMarksBeforePaint, { capture: true })
  }, [reached, skipped])

  return (
    <div
      className={cn('[content-visibility:auto]', !wrap && 'w-max min-w-full')}
      data-log-block=""
      ref={blockRef}
      style={{ containIntrinsicBlockSize: height }}
    >
      {eager || reached ? (
        <LogRows {...rowsProps} skipped={skipped && !eager && marksCanWait} />
      ) : (
        <div style={{ height }} />
      )}
    </div>
  )
}

type SkippableRowsProps = LogRowsProps & { skipped: boolean }

const PROPS_SKIPPED_ROWS_CAN_WAIT_FOR: ReadonlySet<keyof SkippableRowsProps> = new Set([
  'currentMatch',
  'lineId',
  'markedLine',
  'matches',
  'onLinkLine',
  'onToggleGroup',
  'openGroups',
])

const LogRows = memo(function LogRows({ lines, ...rowProps }: SkippableRowsProps) {
  return (
    <div>
      {lines.map((line) => <LogRow key={line.number} line={line} {...rowProps} />)}
    </div>
  )
}, rowsCanWait)

function rowsCanWait(previous: SkippableRowsProps, next: SkippableRowsProps) {
  return (Object.keys(next) as (keyof SkippableRowsProps)[]).every((key) => key === 'skipped'
    || Object.is(previous[key], next[key])
    || (next.skipped && PROPS_SKIPPED_ROWS_CAN_WAIT_FOR.has(key)))
}

function LogRow({
  currentMatch,
  line,
  lineId,
  markedLine,
  matches,
  onLinkLine,
  onToggleGroup,
  openGroups,
  times,
}: Omit<LogRowsProps, 'lines'> & { line: LogLine }) {
  const id = lineId(line)
  const group = line.kind === 'group'
  const open = group && openGroups.has(line.number)
  const pieces = logLinePieces(line, matches.get(line.number) ?? NO_MATCHES, currentMatch)
  return (
    <div
      className={clsx(
        'scroll-mt-[calc(3rem+var(--log-tools,0px))] items-start',
        rowGridClass(times),
        KIND_ROW_CLASS[line.kind],
        markedLine === line.number && 'outline outline-1 -outline-offset-1 outline-border-strong',
        markedLine === line.number && (line.kind === 'output' || line.kind === 'command') && 'bg-info-soft',
      )}
      data-line={line.number}
      id={id}
    >
      <a
        className="select-none pr-3 text-right text-muted-foreground/70 outline-none hover:text-foreground focus-visible:text-foreground focus-visible:underline"
        href={`#${id}`}
        onClick={(event) => {
          event.preventDefault()
          onLinkLine(line)
        }}
      >
        {line.number}
      </a>
      {group ? (
        <button
          aria-expanded={open}
          aria-label={`${open ? 'Collapse' : 'Expand'} ${line.text}`}
          className="flex h-5 items-center text-muted-foreground outline-none hover:text-foreground focus-visible:text-foreground"
          onClick={() => onToggleGroup(line.number)}
          type="button"
        >
          <ChevronRight aria-hidden="true" className={clsx('size-3 transition-transform', open && 'rotate-90')} />
        </button>
      ) : <span />}
      {times ? (
        <span className="select-none text-muted-foreground/70" title={line.time ?? undefined}>
          {line.time?.slice(11, 19) ?? ''}
        </span>
      ) : null}
      <span
        className={clsx('min-w-0 pr-4', group && 'cursor-pointer hover:text-foreground')}
        onClick={group ? () => onToggleGroup(line.number) : undefined}
        style={codeLineStyle(line.text.length)}
      >
        {pieces.map((piece) => (
          <LogPiece key={piece.start} match={piece.match} style={piece.style} text={piece.text} />
        ))}
        {group && !open ? (
          <span className="ml-2 select-none rounded-full bg-muted px-1.5 py-px font-sans text-[11px] text-muted-foreground">
            {line.groupSize} {line.groupSize === 1 ? 'line' : 'lines'}
          </span>
        ) : null}
      </span>
    </div>
  )
}

function rowGridClass(times: boolean) {
  return times
    ? 'grid grid-cols-[var(--log-gutter)_1rem_6.5rem_minmax(0,1fr)]'
    : 'grid grid-cols-[var(--log-gutter)_1rem_minmax(0,1fr)]'
}

function logHeight(lines: readonly LogLine[], openGroups: ReadonlySet<number>, columns: LogColumns | null) {
  let rows = 0
  let groups = 0
  for (const line of lines) {
    const group = line.kind === 'group'
    if (group) groups++
    if (!columns) rows++
    else rows += logTextRows(group && !openGroups.has(line.number) ? `${line.text}  ${line.groupSize} lines` : line.text, columns)
  }
  return `calc(${rows} * 1lh + ${groups} * var(--log-group-padding))`
}

function LogPiece({ match, style, text }: { match: 'current' | 'other' | null; style: LogStyle | null; text: string }) {
  const className = style
    ? clsx(style.tone && TONE_CLASS[style.tone], style.bold && 'font-semibold', style.dim && 'opacity-70')
    : undefined
  if (match) {
    return (
      <mark
        className={clsx('rounded-[2px] text-inherit', match === 'current' ? 'bg-log-match-current' : 'bg-log-match', className)}
        data-current-match={match === 'current' ? '' : undefined}
      >
        {text}
      </mark>
    )
  }
  return className ? <span className={className}>{text}</span> : text
}

function centerInScroller(element: HTMLElement) {
  const scroller = verticalScroller(element)
  const box = element.getBoundingClientRect()
  if (!scroller) {
    window.scrollBy({ top: box.top + box.height / 2 - window.innerHeight / 2 })
    return
  }
  const frame = scroller.getBoundingClientRect()
  scroller.scrollTop += box.top + box.height / 2 - (frame.top + frame.height / 2)
}

export function RunLogPlaceholder() {
  return (
    <div aria-busy="true" aria-label="Loading log" className="space-y-2 px-4 py-2.5" role="status">
      {['w-2/5', 'w-3/4', 'w-1/2', 'w-2/3', 'w-1/3'].map((width) => (
        <div className="flex items-center gap-3" key={width}>
          <span className="h-2.5 w-6 rounded-sm bg-muted" />
          <span className={cn('h-2.5 rounded-sm bg-muted', width)} />
        </div>
      ))}
    </div>
  )
}
