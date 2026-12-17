import { RotateCcw } from 'lucide-react'
import { Select } from '@/components/ui/select'
import type { ThemeType } from '@/lib/use-theme-type'
import { edit, field, options, palettes, type Layer, type Style } from './theme'

export function Controls({ layer, update, style, mode, prefix }: {
  layer: Layer; update: (value: Layer) => void; style: Style; mode: ThemeType; prefix: string
}) {
  const set = (path: string, value: unknown) => update(edit(layer, prefix + path, value))
  function choice(label: string, path: string, values: (string | number | boolean)[]) {
    const current = field(layer, prefix + path) as string | number | boolean | undefined
    const effective = field(style, path) as string | number | boolean | undefined
    return <label className="theme-field">{label}
      <Select value={String(current ?? '')} onChange={event => set(path, values.find(v => String(v) === event.target.value))}>
        <option value="">Inherit{effective !== undefined ? ' · ' + String(effective) : ''}</option>
        {values.map(value => <option key={String(value)} value={String(value)}>{value === true ? 'On' : value === false ? 'Off' : String(value)}</option>)}
      </Select>
    </label>
  }

  function color(key: keyof typeof style.colors.light, label: string) {
    const path = 'colors.' + mode + '.' + key
    const value = style.colors[mode][key]
    return <div className="theme-field">
      <label htmlFor={path}>{label}</label>
      <div className="flex items-center gap-2">
        <input id={path} type="color" value={value} onChange={event => set(path, event.target.value)} />
        <span className="font-mono text-xs">{value}</span>
        {field(layer, prefix + path) !== undefined && <button type="button" className="ml-auto" aria-label={'Inherit ' + label} onClick={() => set(path, undefined)}><RotateCcw size={14} /></button>}
      </div>
    </div>
  }
  return <>
    {choice('Palette', 'palette', Object.keys(palettes))}
    {color('accent', 'Accent')}
    {choice('Headings', 'typography.heading', options.heading)}
    {choice('Spacing', 'density', options.density)}
    <details>
      <summary>More colors · {mode}</summary>
      {color('background', 'Background')}
      {color('surface', 'Surface')}
      {color('foreground', 'Text')}
      {color('muted', 'Muted text')}
      {color('border', 'Border')}
    </details>
    <details>
      <summary>Type, shape and motion</summary>
      {choice('Body', 'typography.body', options.body)}
      {choice('Weight', 'typography.weight', [400, 500, 600, 700])}
      {choice('Code', 'typography.mono', options.mono)}
      {choice('Syntax', 'syntax', options.syntax)}
      {choice('Corners (px)', 'geometry.radius', Array.from({ length: 17 }, (_, i) => i))}
      {choice('Shadows', 'geometry.shadows', [true, false])}
      {choice('Motion', 'motion', options.motion)}
    </details>
  </>
}
