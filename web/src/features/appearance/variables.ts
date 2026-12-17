import type { ThemeType } from '@/lib/use-theme-type'
import { contrastError, palettes, presets, type Style } from './theme'

const fonts: Record<string, string> = {
  Inter: '"Inter Variable", system-ui, sans-serif',
  Georgia: 'Georgia, "Times New Roman", serif',
  System: 'system-ui, sans-serif',
  'Commit Mono': '"Commit Mono", ui-monospace, monospace',
}

const syntax: Record<string, Record<ThemeType, string[]>> = {
  nord: {
    dark: ['#81a1c1', '#ebcb8b', '#88c0d0', '#a3be8c', '#b48ead', '#d08770', '#8fbcbb'],
    light: ['#3b6289', '#855910', '#286675', '#416438', '#794c7d', '#934a32', '#346568'],
  },
  solarized: {
    dark: ['#b8c747', '#e5ad42', '#52bfba', '#55c2bd', '#58aaff', '#de80be', '#c2a4ff'],
    light: ['#636f00', '#885a00', '#146663', '#147470', '#135f96', '#a62865', '#64448b'],
  },
}

export function variables(style: Style, mode: ThemeType, sample = false) {
  const { typography, geometry, density } = style
  const c = contrastError(style, mode) ? palettes.scope[mode] : style.colors[mode]
  const radius = geometry.radius
  const props: Record<string, string> = {}
  const stock = palettes.scope[mode]
  const defaults = presets.scope
  if (sample || c.background !== stock.background || c.foreground !== stock.foreground) {
    props['--background'] = c.background
    props['--foreground'] = c.foreground
    for (const [name, percentage] of Object.entries({ muted: 8, secondary: 4, input: 25, 'border-strong': 32 })) {
      props['--' + name] = `color-mix(in srgb, var(--foreground) ${percentage}%, var(--background))`
    }
  }
  if (sample || c.surface !== stock.surface) props['--surface'] = props['--card'] = props['--popover'] = c.surface
  if (sample || c.muted !== stock.muted) props['--muted-foreground'] = c.muted
  if (sample || c.border !== stock.border) props['--border'] = c.border
  if (sample || c.accent !== stock.accent) {
    props['--theme-accent'] = props['--ring'] = c.accent
    props['--accent'] = 'color-mix(in srgb, var(--theme-accent) 14%, var(--background))'
  }
  if (sample || typography.body !== defaults.typography.body) props['--font-sans'] = fonts[typography.body] ?? 'system-ui'
  if (sample || typography.heading !== defaults.typography.heading) props['--font-heading'] = fonts[typography.heading] ?? 'system-ui'
  if (sample || typography.mono !== defaults.typography.mono) props['--font-mono'] = typography.mono === 'System' ? 'ui-monospace, monospace' : (fonts['Commit Mono'] ?? 'monospace')
  if (sample || typography.weight !== defaults.typography.weight) props['--heading-weight'] = String(typography.weight)
  if (sample || radius !== defaults.geometry.radius) {
    props['--radius-sm'] = Math.round(radius * .67) + 'px'
    props['--radius-md'] = radius + 'px'
    props['--radius-lg'] = radius * 1.5 + 'px'
  }
  if (sample || density !== defaults.density) {
    props['--theme-gap'] = (density === 'compact' ? 12 : density === 'spacious' ? 25 : 18) + 'px'
    props['--theme-leading'] = (density === 'compact' ? 17 : density === 'spacious' ? 24 : 20) + 'px'
    props['--spacing'] = (density === 'compact' ? .22 : density === 'spacious' ? .28 : .25) + 'rem'
  }
  if (!geometry.shadows) props['--shadow-card'] = props['--shadow-pop'] = 'none'
  syntax[style.syntax]?.[mode].forEach((color, index) => { props['--syntax-' + index] = color })
  return props
}
