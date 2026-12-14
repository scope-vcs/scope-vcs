import type { RepoParams } from '@/api/types'
import type { ViewId } from '@/api/types.generated'
import { HistoryFeedState } from '@/features/history/history-feed-state'
import { useHistoryFeed } from '@/features/history/history-feed'
import { useRepositorySearch } from '@/features/repo-search/repository-search-context'
import { VisibilityTimeline } from '@/features/history/visibility-timeline'
import { History } from 'lucide-react'
import { useRepoLayout } from './repo-layout-context'
import { settingsAction, SettingsLabel, settingsRow } from './repo-settings-sections'
import { viewingAsSearch } from './viewing-as'

export function VisibilityLogSection({
  params,
  view,
}: {
  params: RepoParams
  view: ViewId
}) {
  const { repo } = useRepoLayout()
  const { resource } = useHistoryFeed({ view, feed: 'visibility', params })
  const search = useRepositorySearch()
  const count = resource.value?.entries.length
  return (
    <div className="mt-3 scroll-mt-(--app-topbar)" id="history">
      <button className={settingsRow} onClick={() => search.open('visibility')} type="button">
        <SettingsLabel icon={History}>Visibility history</SettingsLabel>
        <span className="text-[13px] text-muted-foreground max-sm:pl-[26px]">
          {resource.error ? 'Unavailable' : count === undefined ? 'Loading…' : count === 0 ? 'No changes'
            : `${count}${resource.value?.next_cursor ? '+' : ''} ${count === 1 ? 'change' : 'changes'}`}
        </span>
        <span className={settingsAction}>Browse</span>
      </button>
      {(resource.status === 'failed' || !!count) && (
        <HistoryFeedState empty="No visibility changes yet." resource={resource}>
          {(page) => (
            <VisibilityTimeline
              entries={page.entries}
              params={params}
              search={viewingAsSearch(view, repo.access.view)}
              view={view}
            />
          )}
        </HistoryFeedState>
      )}
    </div>
  )
}
