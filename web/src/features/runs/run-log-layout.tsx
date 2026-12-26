import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react'
import { flushSync } from 'react-dom'
import type { LogColumns } from './run-log-rows'

const ROUNDING_COLUMNS = 0.01

export function useLogColumns({ gutter, rowClass, wrap }: { gutter: number; rowClass: string; wrap: boolean }) {
  const rulerRef = useRef<HTMLDivElement>(null)
  const [measured, setMeasured] = useState<LogColumns | null>(null)

  useLayoutEffect(() => {
    const ruler = rulerRef.current
    if (!ruler) return
    const measure = () => {
      const next = measureColumns(ruler, gutter)
      if (next) setMeasured((current) => current && sameColumns(current, next) ? current : next)
    }
    measure()
    const observer = new ResizeObserver(() => flushSync(measure))
    for (const cell of ruler.children) observer.observe(cell)
    return () => observer.disconnect()
  }, [gutter, rowClass, wrap])

  return {
    columns: wrap ? measured : null,
    ruler: wrap ? (
      <div aria-hidden="true" className={`invisible h-0 overflow-hidden select-none ${rowClass}`} ref={rulerRef}>
        <span />
        <span className="col-start-[-2] min-w-0 pr-4">
          <span className="block w-0 [overflow-wrap:normal]"><span>a/a</span></span>
        </span>
      </div>
    ) : null,
  }
}

function measureColumns(ruler: HTMLElement, gutter: number): LogColumns | null {
  const [gutterCell, textCell] = ruler.children
  const slash = textCell?.firstElementChild?.firstElementChild
  if (!gutterCell || !textCell || !slash) return null
  const columnWidth = gutterCell.getBoundingClientRect().width / gutter
  if (!columnWidth) return null
  const style = getComputedStyle(textCell)
  const textWidth = textCell.getBoundingClientRect().width - Number.parseFloat(style.paddingRight)
  return {
    count: textWidth / columnWidth + ROUNDING_COLUMNS,
    followsUnicodeBreaks: slash.getClientRects().length > 1,
    tabSize: Number.parseFloat(style.tabSize) || 8,
    widthOf: characterWidths(style.font, columnWidth),
  }
}

function sameColumns(left: LogColumns, right: LogColumns) {
  return Math.floor(left.count) === Math.floor(right.count)
}

function characterWidths(font: string, columnWidth: number) {
  const widths = new Map<string, number>()
  let context: CanvasRenderingContext2D | null = null
  return (character: string) => {
    const known = widths.get(character)
    if (known !== undefined) return known
    if (!context) {
      context = document.createElement('canvas').getContext('2d')
      if (context) context.font = font
    }
    const width = context ? context.measureText(character).width / columnWidth : 1
    widths.set(character, width)
    return width
  }
}

export function useReadingPlace(logRef: RefObject<HTMLDivElement | null>, heights: readonly string[]) {
  const placeRef = useRef<{ element: Element; edge: 'top' | 'bottom'; offset: number } | null>(null)

  useEffect(() => {
    let frame = 0
    let settledWidth: number | null = null
    const remember = () => {
      cancelAnimationFrame(frame)
      const log = logRef.current
      if (!log) return
      const scrolledByResize = settledWidth !== null && settledWidth !== log.clientWidth
      if (scrolledByResize) return
      placeRef.current = readingPlace(log)
      const blockWaitsForItsLines = placeRef.current?.element.matches('[data-log-block]')
      if (blockWaitsForItsLines) frame = requestAnimationFrame(remember)
    }
    const settled = new ResizeObserver(() => {
      settledWidth = logRef.current?.clientWidth ?? null
      remember()
    })
    if (logRef.current) settled.observe(logRef.current)
    remember()
    document.addEventListener('scroll', remember, { capture: true, passive: true })
    return () => {
      cancelAnimationFrame(frame)
      settled.disconnect()
      document.removeEventListener('scroll', remember, { capture: true })
    }
  }, [logRef])

  useLayoutEffect(() => {
    const place = placeRef.current
    if (!place?.element.isConnected) return
    const scroller = verticalScroller(place.element)
    const moved = place.element.getBoundingClientRect()[place.edge] - viewTop(scroller) - place.offset
    if (Math.abs(moved) < 1) return
    if (scroller) scroller.scrollTop += moved
    else window.scrollBy({ top: moved })
  }, [heights])
}

function readingPlace(log: HTMLElement) {
  const top = viewTop(verticalScroller(log))
  const logBox = log.getBoundingClientRect()
  if (logBox.top >= top) return null
  if (logBox.bottom <= top) return { element: log, edge: 'bottom' as const, offset: logBox.bottom - top }
  const block = firstReaching(log.querySelectorAll('[data-log-block]'), top)
  const element = block && (firstReaching(block.querySelectorAll('[data-line]'), top) ?? block)
  return element && { element, edge: 'top' as const, offset: element.getBoundingClientRect().top - top }
}

function viewTop(scroller: Element | null) {
  return Math.max(0, scroller?.getBoundingClientRect().top ?? 0)
}

function firstReaching(elements: NodeListOf<Element>, top: number) {
  let low = 0
  let high = elements.length
  while (low < high) {
    const middle = (low + high) >> 1
    const element = elements[middle]
    if (element && element.getBoundingClientRect().bottom > top) high = middle
    else low = middle + 1
  }
  return elements[low] ?? null
}

export function verticalScroller(element: Element) {
  let scroller = element.parentElement
  while (scroller && !(scroller.scrollHeight > scroller.clientHeight && /auto|scroll/.test(getComputedStyle(scroller).overflowY))) {
    scroller = scroller.parentElement
  }
  return scroller
}
