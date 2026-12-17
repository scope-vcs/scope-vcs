import catalogue from '../../../../crates/scope-api-contract/src/themes.json'
import type { ThemeType } from '@/lib/use-theme-type'

export const { presets, palettes, options, guide } = catalogue
export const surfaces = ['home', 'request', 'code', 'diff'] as const
export type Surface = typeof surfaces[number]
export type Target = 'account' | 'repository' | 'personal'
export type Layer = Record<string, unknown>
export type Layers = Partial<Record<Target, Layer>>
type Colors = typeof palettes.scope.light
export type Style = Omit<typeof presets.scope, 'palette'> & { colors: Record<ThemeType, Colors> }

export function field(layer: Layer, path: string): unknown {
  return path.split('.').reduce<unknown>((value, part) =>
    value && typeof value === 'object' ? (value as Layer)[part] : undefined, layer)
}

export function edit(layer: Layer, path: string, value: unknown): Layer {
  const [key, ...rest] = path.split('.')
  if (!key) return layer
  const copy = { ...layer }
  const next = rest.length ? edit((copy[key] ?? {}) as Layer, rest.join('.'), value) : value
  if (next === undefined || (next && typeof next === 'object' && !Object.keys(next).length)) delete copy[key]
  else copy[key] = next
  return copy
}

const colorFields = Object.fromEntries(Object.keys(palettes.scope.light).map(key => [key, 'color']))
const styleFields = {
  palette: Object.keys(palettes),
  colors: { light: colorFields, dark: colorFields },
  typography: { heading: options.heading, body: options.body, mono: options.mono, weight: [400, 500, 600, 700] },
  geometry: { radius: 'radius', shadows: [true, false] },
  density: options.density,
  motion: options.motion,
  syntax: options.syntax,
}

export function themeFields(target: Target) {
  return {
    ...styleFields, name: 'name', extends: Object.keys(presets),
    surfaces: Object.fromEntries(surfaces.map(key => [key, styleFields])),
    ...(target === 'account' ? { repositoryThemes: [true, false] } : {}),
  }
}

function check(value: unknown, rule: unknown, path: string) {
  if (Array.isArray(rule)) {
    if (rule.includes(value)) return
  } else if (rule === 'color') {
    if (typeof value === 'string' && /^#[0-9a-f]{6}$/i.test(value)) return
  } else if (rule === 'name') {
    if (typeof value === 'string' && value.trim() && Array.from(value).length <= 80 && !/\p{Cc}/u.test(value)) return
  } else if (rule === 'radius') {
    if (typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= 16) return
  } else if (rule && typeof rule === 'object' && value && typeof value === 'object' && !Array.isArray(value)) {
    for (const [key, child] of Object.entries(value)) {
      if (!Object.hasOwn(rule, key)) throw new Error(`Unknown field ${path}.${key}`)
      check(child, (rule as Layer)[key], path + '.' + key)
    }
    return
  }
  throw new Error(`Invalid value for ${path}`)
}

export function parseTheme(text: string, target: Target): Layer {
  if (new TextEncoder().encode(text).length > 16384) throw new Error('Use at most 16 KiB of JSON.')
  const layer: unknown = JSON.parse(text)
  check(layer, themeFields(target), 'theme')
  return layer as Layer
}

function merge(base: Layer, patch: Layer): Layer {
  const result = { ...base }
  for (const [key, value] of Object.entries(patch)) {
    result[key] = value && typeof value === 'object'
      ? merge((base[key] ?? {}) as Layer, value as Layer)
      : value
  }
  return result
}

function expand(layer: Layer): Layer {
  const { palette, extends: preset, ...rest } = layer
  const base = preset ? expand(presets[preset as keyof typeof presets]) : {}
  return merge(palette ? merge(base, { colors: palettes[palette as keyof typeof palettes] }) : base, rest)
}

export function resolve(layers: Layers, surface?: Surface): Style {
  let style = expand(presets.scope)
  let overrides = {}
  for (const layer of [layers.account, layers.account?.repositoryThemes === false ? undefined : layers.repository, layers.personal]) {
    if (!layer) continue
    style = merge(style, expand(layer))
    const patch = surface && (layer.surfaces as Layer | undefined)?.[surface]
    if (patch) overrides = merge(overrides, expand(patch as Layer))
  }
  return merge(style, overrides) as Style
}

function luminance(hex: string) {
  return [0.2126, 0.7152, 0.0722].reduce((sum, weight, i) => {
    const c = parseInt(hex.slice(1 + i * 2, 3 + i * 2), 16) / 255
    return sum + weight * (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4)
  }, 0)
}

export function contrastError(style: Style, mode: ThemeType) {
  const colors = style.colors[mode]
  const status = luminance(catalogue.statusContrast[mode])
  for (const key of ['background', 'surface'] as const) {
    const bg = luminance(colors[key])
    const ratio = mode === 'light' ? (bg + .05) / (status + .05) : (status + .05) / (bg + .05)
    if (ratio < 4.5) return `${mode} ${key} needs at least 4.5:1 contrast against status text.`
  }
  for (const ink of ['foreground', 'muted', 'accent'] as const) {
    for (const paper of ['background', 'surface'] as const) {
      const a = luminance(colors[ink])
      const b = luminance(colors[paper])
      const ratio = (Math.max(a, b) + .05) / (Math.min(a, b) + .05)
      if (ratio < 4.5) return `${mode} ${ink} on ${paper} has ${ratio.toFixed(2)}:1 contrast. Use at least 4.5:1.`
    }
  }
  return null
}
