import type { ImportGitHubRepositoryInput } from '@/api/types'
import type { GitHubSetupResponse } from '@/api/types.generated'
import { PageErrorAlert } from '@/components/page-error-alert'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { Download, LoaderCircle } from 'lucide-react'
import { useId, useState } from 'react'
import { GitHubPublicSharingConsent } from './github-public-sharing-consent'
import {
  canImportGitHubRepository,
  githubImportInput,
  needsPublicSharingConsent,
  type GitHubImportChoice,
} from './github-setup-model'

const FILTER_FROM = 8

export function GitHubImportForm({
  error,
  onImport,
  pending,
  setup,
}: {
  error: string | null
  onImport: (input: ImportGitHubRepositoryInput) => void
  pending: boolean
  setup: GitHubSetupResponse
}) {
  const id = useId()
  const importable = setup.repositories.filter(canImportGitHubRepository)
  const [only] = importable.length === 1 ? importable : []
  const [selected, setSelected] = useState<number | null>(only?.id ?? null)
  const [filter, setFilter] = useState('')
  const [choice, setChoice] = useState<GitHubImportChoice>({
    approvedPublicId: null,
    keepInSync: true,
    name: only ? repositoryName(only.full_name) : '',
    visibility: 'private',
  })
  const source = setup.repositories.find((repository) => repository.id === selected)
  const input = githubImportInput(setup, source, choice)
  const wanted = filter.trim().toLowerCase()
  const listed = setup.repositories.filter(({ full_name, id: repositoryId }) =>
    repositoryId === selected || full_name.toLowerCase().includes(wanted))
  const change = (next: Partial<GitHubImportChoice>) => setChoice((current) => ({ ...current, ...next }))

  return (
    <form
      className="space-y-6"
      onSubmit={(event) => {
        event.preventDefault()
        if (!pending && input) onImport(input)
      }}
    >
      <fieldset className="min-w-0" disabled={pending}>
        <legend className="mb-2 text-base font-semibold tracking-tight">GitHub repository</legend>
        {setup.repositories.length > FILTER_FROM && (
          <Input
            aria-label="Find a repository"
            className="mb-2"
            onChange={(event) => setFilter(event.target.value)}
            onKeyDown={(event) => { if (event.key === 'Enter') event.preventDefault() }}
            placeholder="Find a repository"
            type="search"
            value={filter}
          />
        )}
        <div className="max-h-[19.25rem] overflow-y-auto">
          {listed.map((repository) => {
            const available = canImportGitHubRepository(repository)
            return (
              <label
                className="flex min-h-11 cursor-pointer items-center gap-3 px-2 py-2 hover:bg-muted has-checked:bg-success-soft has-disabled:cursor-not-allowed has-disabled:text-muted-foreground"
                key={repository.id}
              >
                <input
                  checked={selected === repository.id}
                  className="size-4 shrink-0 accent-success"
                  disabled={!available}
                  name="github-repository"
                  onChange={() => {
                    setSelected(repository.id)
                    change({ approvedPublicId: null, name: repositoryName(repository.full_name) })
                  }}
                  type="radio"
                />
                <span className="min-w-0 flex-1 font-mono text-[13px]">{repository.full_name}</span>
                <span className="text-right text-[13px] text-muted-foreground">
                  {available
                    ? repository.private ? 'Private' : 'Public'
                    : `Rename ${repository.default_branch} to main first`}
                </span>
              </label>
            )
          })}
          {listed.length === 0 && <p className="px-2 py-3 text-muted-foreground">No matching repositories</p>}
        </div>
      </fieldset>

      {source && (
        <>
          <div>
            <label className="mb-2 block font-medium" htmlFor={`${id}-name`}>Name on Scope</label>
            <Input
              autoCapitalize="none"
              autoComplete="off"
              disabled={pending}
              id={`${id}-name`}
              maxLength={80}
              onChange={(event) => change({ name: event.target.value })}
              pattern="[A-Za-z0-9._\-]+"
              required
              spellCheck={false}
              title="Letters, numbers, dots, dashes and underscores"
              value={choice.name}
            />
          </div>
          <fieldset disabled={pending}>
            <legend className="mb-1 font-medium">Who can read the files on Scope</legend>
            <VisibilityOption
              checked={choice.visibility === 'private'}
              label="Only people you add"
              onChoose={() => change({ visibility: 'private' })}
            />
            <VisibilityOption
              checked={choice.visibility === 'public'}
              label="Anyone"
              onChoose={() => change({ visibility: 'public' })}
            />
          </fieldset>
          <label className="flex min-h-11 cursor-pointer items-center justify-between gap-4" htmlFor={`${id}-sync`}>
            <span className="font-medium">Keep main in sync, both ways</span>
            <Switch
              checked={choice.keepInSync}
              disabled={pending}
              id={`${id}-sync`}
              onCheckedChange={(keepInSync) => change({ keepInSync })}
              type="button"
            />
          </label>
          {needsPublicSharingConsent(source, choice) && (
            <div className="space-y-3 leading-5">
              <GitHubPublicSharingConsent
                approved={choice.approvedPublicId === source.id}
                disabled={pending}
                fullName={source.full_name}
                onChange={(approved) => change({ approvedPublicId: approved ? source.id : null })}
              />
            </div>
          )}
          {error && <PageErrorAlert className="mt-0" title="Repository not imported">{error}</PageErrorAlert>}
          <Button disabled={pending || !input} type="submit">
            {pending ? <LoaderCircle className="animate-spin" /> : <Download />}
            Import repository
          </Button>
        </>
      )}
    </form>
  )
}

function VisibilityOption({
  checked,
  label,
  onChoose,
}: {
  checked: boolean
  label: string
  onChoose: () => void
}) {
  return (
    <label className="flex min-h-10 cursor-pointer items-center gap-3">
      <input checked={checked} className="size-4 shrink-0 accent-success" name="scope-visibility" onChange={onChoose} type="radio" />
      {label}
    </label>
  )
}

function repositoryName(fullName: string) {
  return fullName.slice(fullName.indexOf('/') + 1)
}
