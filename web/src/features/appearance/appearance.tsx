import { createContext, useLayoutEffect, useMemo, useState, type ReactNode } from 'react'
import { Link, ScriptOnce, useMatch, useRouterState } from '@tanstack/react-router'
import { useHydrated } from '@/lib/use-hydrated'
import { useThemeType, type ThemeType } from '@/lib/use-theme-type'
import type { RepoSummaryResponse } from '@/api/types.generated'
import { useLayers } from './theme-resource'
import { parseTheme, resolve, type Style, type Surface, type Target } from './theme'
import { variables } from './variables'

type Preview = { target: Target; source: string; version: number }
export const PreviewContext = createContext<{
  preview: Preview | null
  setPreview: (draft: Preview | null) => void
}>({ preview: null, setPreview: () => {} })

export function AccountAppearance() {
  const repo = useMatch({ from: '/$owner/$repo', shouldThrow: false })
  return repo ? null : <Appearance />
}

function surfaceFor(route: string): Surface | undefined {
  if (route.endsWith('/_code/')) return 'home'
  if (route.endsWith('/_code/code')) return 'code'
  if (route.endsWith('/changes') || route.includes('/updates/')) return 'diff'
  return route.includes('/requests') ? 'request' : undefined
}

function rootAppearance(style: Style, mode: ThemeType) {
  const properties = variables(style, mode)
  const names = Object.keys(properties)
  return names.length || style.motion !== 'system' ? { names: [style.motion, ...names].join(' '), properties } : null
}

function firstPaintScript(style: Style) {
  const dark = rootAppearance(style, 'dark')
  const light = rootAppearance(style, 'light')
  if (!dark && !light) return null
  const modes = JSON.stringify({ dark, light }).replaceAll('<', '\\u003c')
  return `(function(m){var e=document.documentElement,a=m[e.classList.contains('dark')?'dark':'light'];if(!a)return;for(var k in a.properties)e.style.setProperty(k,a.properties[k]);e.dataset.appearance=a.names})(${modes})`
}

export function Appearance({ repo, children }: { repo?: RepoSummaryResponse; children?: ReactNode }) {
  const { layers } = useLayers(repo)
  const [preview, setPreview] = useState<Preview | null>(null)
  const mode = useThemeType()
  const hydrated = useHydrated()
  const route = useRouterState({ select: state => state.matches.at(-1)?.routeId ?? '' })
  const active = preview && !route.endsWith('/settings') ? preview : null
  const surface = surfaceFor(route)
  const { account, repository, personal } = layers
  const style = useMemo(() => {
    const effective = active?.target === 'repository' ? {} : { account, repository, personal }
    return resolve(active ? { ...effective, [active.target]: parseTheme(active.source, active.target) } : effective, surface)
  }, [account, repository, personal, active, surface])
  const firstPaint = hydrated ? null : firstPaintScript(style)
  const appearance = useMemo(() => rootAppearance(style, mode), [style, mode])
  useLayoutEffect(() => {
    if (!appearance || !hydrated) return
    const { names, properties } = appearance
    const root = document.documentElement
    for (const [key, value] of Object.entries(properties)) root.style.setProperty(key, value)
    root.dataset.appearance = names
    window.dispatchEvent(new Event('scope-appearance-change'))
    return () => {
      for (const key of Object.keys(properties)) root.style.removeProperty(key)
      delete root.dataset.appearance
      window.dispatchEvent(new Event('scope-appearance-change'))
    }
  }, [appearance, hydrated])

  return <PreviewContext.Provider value={{ preview, setPreview }}>
    {firstPaint && <ScriptOnce>{firstPaint}</ScriptOnce>}
    {children}
    {active && repo && <div className="fixed inset-x-0 bottom-4 z-50 mx-auto flex w-fit max-w-full items-center gap-4 rounded-md border bg-popover px-4 py-2 text-sm shadow-lg">
      <span>Theme preview</span>
      <Link className="font-medium underline" to="/$owner/$repo/settings" params={{ owner: repo.owner_handle, repo: repo.name }} search={{ section: 'appearance' }}>Back to editor</Link>
      <button type="button" onClick={() => setPreview(null)}>Exit</button>
    </div>}
  </PreviewContext.Provider>
}
