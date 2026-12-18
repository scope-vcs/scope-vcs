import { useEffect, useEffectEvent, useRef, useState } from 'react'
import { LoaderCircle, Play, Square } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { useThemeType } from '@/lib/use-theme-type'
import { readPresentationOrigin } from '@/lib/presentation-runtime'

const palette = [
  'background', 'surface', 'card', 'secondary', 'muted', 'muted-foreground', 'foreground',
  'border', 'border-strong', 'success', 'success-strong', 'success-soft', 'success-border',
  'accent', 'theme-accent', 'warning', 'warning-soft', 'danger', 'danger-soft', 'info-strong',
]

const origin = readPresentationOrigin()
const runnerUrl = import.meta.env.DEV ? '/__scope_demo'
  : origin && typeof location !== 'undefined' && origin !== location.origin ? origin + '/index.html' : null
export const demosEnabled = import.meta.env.DEV || Boolean(origin)

export function useDemoPlayback(source: string | undefined) {
  const initial = { source, playing: import.meta.env.DEV, error: '', attempt: 0 }
  const [playback, setPlayback] = useState(initial)
  if (source !== playback.source) setPlayback(initial)
  return {
    ...playback,
    stop: (error = '') => setPlayback({ source, playing: false, error, attempt: playback.attempt + 1 }),
    start: () => {
      if (!runnerUrl) {
        setPlayback({ ...playback, playing: false, error: 'The demo needs a separate HTTPS origin.' })
        return
      }
      setPlayback({ ...playback, playing: true, error: '' })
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
  const playback = featured ?? local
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

  return (
    <figure ref={figure} className="scope-demo relative">
      <DemoPlayer
        key={playback.attempt + style + source}
        name={name}
        source={source}
        style={style}
        playback={playback}
        featured={!!featured}
      />
    </figure>
  )
}

function DemoPlayer({ name, source, style, playback, featured }: {
  name: string
  source: string
  style: string
  playback: ReturnType<typeof useDemoPlayback>
  featured: boolean
}) {
  const { playing, error, start, stop } = playback
  const failed = useEffectEvent((reason: string) => stop(reason))
  const [runner, setRunner] = useState<HTMLIFrameElement | null>(null)
  const [height, setHeight] = useState(0)
  const pending = playing && !height

  useEffect(() => {
    if (!pending) return
    const timer = setTimeout(() => failed('The demo did not start.'), 8000)
    return () => clearTimeout(timer)
  }, [pending])

  useEffect(() => {
    if (!playing || !runner) return
    const channel = new MessageChannel()
    channel.port1.onmessage = ({ data }) => {
      if (data === 'overflow') failed('The demo is wider than this view.')
      else if (typeof data !== 'number' || !Number.isFinite(data) || data < 1 || data > 2400) failed('The demo could not be displayed.')
      else setHeight(Math.max(60, data + 2))
    }
    runner.contentWindow?.postMessage({ source, style }, '*', [channel.port2])
    return () => channel.port1.close()
  }, [runner, source, style, playing])

  const preload = playback.attempt === 0
  return (
    <>
      {(!featured || !height) && (
        <figcaption>
          <span>Agent demo · {name}</span>
          <Button size="sm" variant="ghost" onClick={playing ? () => stop() : start}>
            {pending ? <><LoaderCircle className="motion-safe:animate-spin"/>Cancel</>
              : playing ? <><Square/>Stop</> : <><Play/>Run demo</>}
          </Button>
        </figcaption>
      )}
      {error && <p role="alert">{error}</p>}
      {!height && !error && <p>Interactive example from the request author. Use sample data only.</p>}
      {style && runnerUrl && !error && (playing || preload) && (
        <div inert={!height} className={height ? undefined : 'absolute inset-0 overflow-clip opacity-0'}>
          <iframe
            src={runnerUrl}
            style={height ? { height } : undefined}
            title={name + ' demo'}
            sandbox="allow-scripts"
            referrerPolicy="no-referrer"
            onLoad={event => runner ? stop('Demo navigation stopped.') : setRunner(event.currentTarget)}
          />
        </div>
      )}
    </>
  )
}
