import { createContext, use, useMemo, useState, type ReactNode } from 'react'
import type { RepositorySearchFilter } from './repository-search-model'

type SearchSession = { mode: RepositorySearchFilter; query: string }

type RepositorySearchContextValue = {
  session: SearchSession | null
  open: (mode?: RepositorySearchFilter, query?: string) => void
  close: () => void
}

const RepositorySearchContext = createContext<RepositorySearchContextValue | null>(null)

export function RepositorySearchProvider({ children }: { children: ReactNode }) {
  const [session, setSession] = useState<SearchSession | null>(null)
  const value = useMemo<RepositorySearchContextValue>(() => ({
    session,
    open: (mode = 'all', query = '') => setSession({ mode, query }),
    close: () => setSession(null),
  }), [session])
  return <RepositorySearchContext value={value}>{children}</RepositorySearchContext>
}

export function useRepositorySearch() {
  const value = use(RepositorySearchContext)
  if (!value) throw new Error('Repository search is unavailable outside a repository.')
  return value
}
