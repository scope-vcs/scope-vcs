import { useRepoViews } from '@/features/repo-detail/repo-layout-context'
import { LoaderCircle } from 'lucide-react'
import { FileChoices, SetupSteps } from './file-choices'
import { importChoices, starterZones, type Assignments } from './sharing'

export function ImportZones({ roots, paths, onChange }: {
  roots: string[]
  paths: Assignments
  onChange: (paths: Assignments) => void
}) {
  const views = useRepoViews()
  const zones = starterZones(views, 'private')
  const choices = importChoices(roots)
  return (
    <div className="@container mx-auto max-w-3xl space-y-5 text-sm wrap-anywhere">
      <SetupSteps step={2} importing />
      <div className="space-y-2">
        <h1 className="page-title">Group files into zones</h1>
        <p className="text-muted-foreground">Pick a zone for each folder. Views combine zones for different people.</p>
      </div>
      <p role="status" className="flex items-center gap-2">
        <LoaderCircle aria-hidden className="size-4 shrink-0 animate-spin" />
        Importing from GitHub. Review your choices when the files arrive.
      </p>
      {zones && choices.length > 0 && <FileChoices roots={choices} files={[]} zones={zones} paths={paths} onChange={onChange} />}
    </div>
  )
}
