import { ProjectionHero } from './projection-hero'
import { RepoCloneCommand } from './repo-clone-dropdown'
import type { SharedLayoutComponentName } from './shared-layout-components'

export function SharedLayoutComponent({ name }: { name: SharedLayoutComponentName }) {
  return name === 'clone' ? <RepoCloneCommand /> : <ProjectionHero />
}
