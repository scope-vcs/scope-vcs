import { createContext, useLayoutEffect, useMemo, useState, type ReactNode } from 'react'
import { Link, useMatch, useRouterState } from '@tanstack/react-router'
import { useThemeType } from '@/lib/use-theme-type'
import type { RepoSummaryResponse } from '@/api/types.generated'
import { useLayers } from './theme-resource'
import { parseTheme, resolve, type Target, type Surface } from './theme'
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

export function Appearance({ repo, children }: { repo?: RepoSummaryResponse; children?: ReactNode }) {
  const { layers } = useLayers(repo)
  const [preview, setPreview] = useState<Preview | null>(null)
  const mode = useThemeType()
  const route = useRouterState({ select: state => state.matches.at(-1)?.routeId ?? '' })
  const active = preview && !route.endsWith('/settings') ? preview : null
  const surface = surfaceFor(route)
  const { account, repository, personal } = layers
  const appearance = useMemo(() => {
    const effective = active?.target === 'repository' ? {} : { account, repository, personal }
    const style = resolve(active ? { ...effective, [active.target]: parseTheme(active.source, active.target) } : effective, surface)
    return { properties: variables(style, mode), motion: style.motion }
  }, [account, repository, personal, active, surface, mode])
  useLayoutEffect(() => {
    const { properties, motion } = appearance
    if (!Object.keys(properties).length && motion === 'system') return
    const root = document.documentElement
    for (const [key, value] of Object.entries(properties)) root.style.setProperty(key, value)
    root.dataset.appearance = [motion, ...Object.keys(properties)].join(' ')
    window.dispatchEvent(new Event('scope-appearance-change'))
    return () => {
      for (const key of Object.keys(properties)) root.style.removeProperty(key)
      delete root.dataset.appearance
      window.dispatchEvent(new Event('scope-appearance-change'))
    }
  }, [appearance])

  return <PreviewContext.Provider value={{ preview, setPreview }}>
    {children}
    {active && repo && <div className="fixed inset-x-0 bottom-4 z-50 mx-auto flex w-fit max-w-full items-center gap-4 rounded-md border bg-popover px-4 py-2 text-sm shadow-lg">
      <span>Theme preview</span>
      <Link className="font-medium underline" to="/$owner/$repo/settings" params={{ owner: repo.owner_handle, repo: repo.name }} search={{ section: 'appearance' }}>Back to editor</Link>
      <button type="button" onClick={() => setPreview(null)}>Exit</button>
    </div>}
  </PreviewContext.Provider>
}
