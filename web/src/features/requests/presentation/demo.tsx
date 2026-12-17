import { useEffect, useEffectEvent, useRef, useState } from 'react'
import { Play, Square } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { useThemeType } from '@/lib/use-theme-type'
import { readPresentationOrigin } from '@/lib/presentation-runtime'
import { createBoundedCache } from '@/lib/bounded-cache'
import { onViewerChange } from '@/lib/viewer-state'

const palette = [
  'background', 'surface', 'card', 'secondary', 'muted', 'muted-foreground', 'foreground',
  'border', 'border-strong', 'success', 'success-strong', 'success-soft', 'success-border',
  'accent', 'theme-accent', 'warning', 'warning-soft', 'danger', 'danger-soft', 'info-strong',
]

const measuredHeights = createBoundedCache<string, number>({ maxEntries: 16 })
onViewerChange(() => measuredHeights.clear())

const origin = readPresentationOrigin()
export const demosEnabled = import.meta.env.DEV || Boolean(origin)

export function useDemoPlayback(source: string | undefined) {
  const [playback, setPlayback] = useState({ source, playing: import.meta.env.DEV, error: '' })
  if (source !== playback.source) setPlayback({ source, playing: import.meta.env.DEV, error: '' })
  return {
    ...playback,
    stop: (error = '') => setPlayback({ source, playing: false, error }),
    start: () => {
      if (!import.meta.env.DEV && origin === location.origin) {
        setPlayback({ source, playing: false, error: 'The demo needs a separate HTTPS origin.' })
        return
      }
      setPlayback({ source, playing: true, error: '' })
    },
  }
}

export function RequestDemo({ name, source, featured }: {
  name: string
  source: string
  featured?: ReturnType<typeof useDemoPlayback>
}) {
  const theme = useThemeType()
  const local = useDemoPlayback(source)
  const { playing, error, start, stop } = featured ?? local
  const failed = useEffectEvent((reason: string) => stop(reason))
  const figure = useRef<HTMLElement>(null)
  const [style, setStyle] = useState('')
  useEffect(() => {
    const element = figure.current
    if (!element) return
    const refresh = () => {
      const colors = getComputedStyle(element)
      const scheme = colors.colorScheme === 'dark' || colors.colorScheme === 'light' ? colors.colorScheme : theme
      setStyle('color-scheme:' + scheme + ';' + palette.map(key =>
        '--' + key + ':' + colors.getPropertyValue('--' + key)).join(';'))
    }
    refresh()
    window.addEventListener('scope-appearance-change', refresh)
    return () => window.removeEventListener('scope-appearance-change', refresh)
  }, [theme])

  const frame = useRef<HTMLIFrameElement>(null)
  const height = measuredHeights.peek(source)
  useEffect(() => {
    const element = frame.current
    if (!element) return
    const channel = new MessageChannel()
    const timer = setTimeout(() => failed('The demo did not start.'), 8000)
    channel.port1.onmessage = ({ data }) => {
      clearTimeout(timer)
      if (data === 'overflow') failed('The demo is wider than this view.')
      else if (typeof data !== 'number' || !Number.isFinite(data) || data < 1 || data > 2400) failed('The demo could not be displayed.')
      else {
        const next = Math.max(60, data + 2)
        measuredHeights.set(source, next)
        element.style.height = next + 'px'
      }
    }
    let loaded = false
    element.onload = () => {
      if (loaded) return failed('Demo navigation stopped.')
      loaded = true
      element.contentWindow?.postMessage({ source, style }, '*', [channel.port2])
    }
    element.src = import.meta.env.DEV ? '/__scope_demo' : origin + '/index.html'
    return () => {
      element.onload = null
      clearTimeout(timer)
      channel.port1.close()
    }
  }, [source, style, playing])
  return (
    <figure ref={figure} className="scope-demo">
      {(!featured || !playing) && (
        <figcaption>
          <span>Agent demo · {name}</span>
          <Button size="sm" variant="ghost" onClick={playing ? () => stop() : start}>
            {playing ? <><Square/>Stop</> : <><Play/>Run demo</>}
          </Button>
        </figcaption>
      )}
      {playing && style && <iframe key={style + source} ref={frame} style={height ? { height } : undefined} title={name + ' demo'} sandbox="allow-scripts" referrerPolicy="no-referrer" />}
      {error && <p role="alert">{error}</p>}
      {!playing && !error && <p>Interactive example from the request author. Use sample data only.</p>}
    </figure>
  )
}
