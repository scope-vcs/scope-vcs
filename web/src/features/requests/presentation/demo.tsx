import { useEffect, useRef, useState } from 'react'
import { Play, Square } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { useThemeType } from '@/lib/use-theme-type'
import { presentationOrigin } from '@/lib/presentation-origin'

const palette = [
  'background', 'card', 'secondary', 'muted', 'muted-foreground', 'foreground',
  'border', 'border-strong', 'success', 'success-strong', 'success-soft', 'success-border',
  'accent', 'warning', 'warning-soft', 'danger', 'danger-soft', 'info-strong',
]

const origin = presentationOrigin(import.meta.env.VITE_SCOPE_PRESENTATION_ORIGIN as unknown)
export const demosEnabled = import.meta.env.DEV || Boolean(origin)

export function RequestDemo({ name, source }: { name: string; source: string }) {
  const theme = useThemeType()
  const [playing, setPlaying] = useState(import.meta.env.DEV)
  const [error, setError] = useState('')
  const frame = useRef<HTMLIFrameElement>(null)
  useEffect(() => {
    const element = frame.current
    if (!element) return
    const colors = getComputedStyle(document.documentElement)
    const style = 'color-scheme:' + theme + ';' + palette.map(key =>
      '--' + key + ':' + colors.getPropertyValue('--' + key)).join(';')
    const channel = new MessageChannel()
    function stop(reason: string) {
      setError(reason)
      setPlaying(false)
    }
    const timer = setTimeout(() => stop('The demo did not start.'), 8000)
    channel.port1.onmessage = ({ data }) => {
      clearTimeout(timer)
      if (data === 'overflow') stop('The demo is wider than this view.')
      else if (typeof data !== 'number' || !Number.isFinite(data) || data < 1 || data > 2400) stop('The demo could not be displayed.')
      else element.style.height = Math.max(60, data + 2) + 'px'
    }
    let loaded = false
    element.onload = () => {
      if (loaded) return stop('Demo navigation stopped.')
      loaded = true
      element.contentWindow?.postMessage({ source, style }, '*', [channel.port2])
    }
    element.src = import.meta.env.DEV ? '/__scope_demo' : origin + '/index.html'
    return () => {
      element.onload = null
      clearTimeout(timer)
      channel.port1.close()
    }
  }, [source, theme, playing])
  return (
    <figure className="scope-demo">
      <figcaption>
        <span>Agent demo · {name}</span>
        <Button size="sm" variant="ghost" onClick={() => {
          if (!import.meta.env.DEV && origin === location.origin) {
            setError('The demo needs a separate HTTPS origin.')
            return
          }
          setError('')
          setPlaying(!playing)
        }}>
          {playing ? <><Square/>Stop</> : <><Play/>Run demo</>}
        </Button>
      </figcaption>
      {playing && <iframe key={theme + source} ref={frame} title={name + ' demo'} sandbox="allow-scripts" referrerPolicy="no-referrer" />}
      {error && <p role="alert">{error}</p>}
      {!playing && !error && <p>Interactive example from the request author. Use sample data only.</p>}
    </figure>
  )
}
