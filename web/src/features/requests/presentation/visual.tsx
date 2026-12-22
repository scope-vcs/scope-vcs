import { useEffect, useEffectEvent, useRef, useState } from 'react'
import { Maximize2 } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { PopOut } from '@/components/ui/pop-out'
import { useThemeType } from '@/lib/use-theme-type'
import { readPresentationOrigin } from '@/lib/presentation-runtime'

const palette = [
  'background', 'surface', 'card', 'secondary', 'muted', 'muted-foreground', 'foreground',
  'border', 'border-strong', 'success', 'success-strong', 'success-soft', 'success-border',
  'accent', 'theme-accent', 'warning', 'warning-soft', 'danger', 'danger-soft', 'info-strong',
]

const origin = readPresentationOrigin()
const runnerUrl = import.meta.env.DEV ? '/__scope_visual'
  : origin && typeof location !== 'undefined' && origin !== location.origin ? origin + '/index.html' : null
export const visualsEnabled = import.meta.env.DEV || Boolean(origin)

export function RequestVisual({ name, source }: { name: string; source: string }) {
  const theme = useThemeType()
  const figure = useRef<HTMLElement>(null)
  const [style, setStyle] = useState('')
  const [attempt, setAttempt] = useState(0)
  const [error, setError] = useState('')
  const [height, setHeight] = useState(0)
  const [enlarged, setEnlarged] = useState(false)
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

  const problem = error || (style && !runnerUrl ? 'This visual needs a separate HTTPS origin.' : '')
  const loading = !height && !problem
  return (
    <figure ref={figure} aria-busy={loading} className={loading ? 'scope-visual evidence-loading' : 'scope-visual'}>
      {problem ? (
        <p role="alert">
          {problem}
          {runnerUrl && <Button size="sm" variant="secondary" onClick={() => { setError(''); setEnlarged(false); setAttempt(attempt + 1) }}>Retry</Button>}
        </p>
      ) : (
        <PopOut label={name} onOpenChange={setEnlarged} open={enlarged}>
          <div className="group-open/pop-out:max-h-[calc(100dvh-5.75rem)] group-open/pop-out:w-[min(90rem,100vw-2rem)] group-open/pop-out:overflow-y-auto group-open/pop-out:px-4">
            {style && runnerUrl && (
              <VisualFrame key={attempt + style} name={name} source={source} style={style} height={height} runnerUrl={runnerUrl} onEscape={() => setEnlarged(false)} onFail={setError} onHeight={setHeight} />
            )}
          </div>
        </PopOut>
      )}
      {height > 0 && !problem && (
        <figcaption>
          <Button aria-label={`Enlarge ${name}`} size="icon-sm" title="Enlarge" variant="ghost" onClick={() => setEnlarged(true)}>
            <Maximize2 />
          </Button>
        </figcaption>
      )}
    </figure>
  )
}

function VisualFrame({ name, source, style, height, runnerUrl, onEscape, onFail, onHeight }: {
  name: string
  source: string
  style: string
  height: number
  runnerUrl: string
  onEscape: () => void
  onFail: (reason: string) => void
  onHeight: (height: number) => void
}) {
  const [runner, setRunner] = useState<HTMLIFrameElement | null>(null)
  const [ready, setReady] = useState(false)
  const receive = useEffectEvent((data: unknown) => {
    if (data === 'escape') onEscape()
    else if (data === 'overflow') onFail('This visual is wider than the page.')
    else if (typeof data !== 'number' || !Number.isFinite(data) || data < 1 || data > 2400) onFail('This visual could not be displayed.')
    else {
      setReady(true)
      onHeight(data)
    }
  })

  useEffect(() => {
    if (ready) return
    const timer = setTimeout(() => onFail('This visual did not load.'), 8000)
    return () => clearTimeout(timer)
  }, [ready, onFail])

  useEffect(() => {
    if (!runner) return
    const channel = new MessageChannel()
    channel.port1.onmessage = ({ data }) => receive(data)
    runner.contentWindow?.postMessage({ source, style }, '*', [channel.port2])
    return () => channel.port1.close()
  }, [runner, source, style])

  return (
    <iframe
      src={runnerUrl}
      className={ready ? undefined : 'opacity-0'}
      style={height ? { height } : undefined}
      inert={!ready}
      title={name}
      sandbox="allow-scripts"
      referrerPolicy="no-referrer"
      onLoad={event => runner ? onFail('This visual tried to leave the page.') : setRunner(event.currentTarget)}
    />
  )
}
