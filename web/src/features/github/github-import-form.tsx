import type { ImportGitHubRepositoryInput } from '@/api/types'
import type { GitHubSetupResponse } from '@/api/types.generated'
import { GitHubMark } from '@/components/github-mark'
import { PageErrorAlert } from '@/components/page-error-alert'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { ArrowLeftRight, ArrowRight, ChevronDown, Download, GitBranch, Globe, LoaderCircle, LockKeyhole, TriangleAlert, UsersRound } from 'lucide-react'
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
    keepInSync: false,
    teamView: true,
    trustedToolsRepo: null,
    name: only ? repositoryName(only.full_name) : '',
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
                    change({ approvedPublicId: null, keepInSync: false, teamView: true, trustedToolsRepo: null, name: repositoryName(repository.full_name) })
                  }}
                  type="radio"
                />
                <span className="min-w-0 flex-1 font-mono text-[13px] wrap-anywhere">{repository.full_name}</span>
                <span className="flex items-center gap-1.5 text-right text-[13px] text-muted-foreground">
                  {available
                    ? repository.private ? <><LockKeyhole aria-hidden className="size-3.5" />Private</> : <><Globe aria-hidden className="size-3.5" />Public</>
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
          <dl className="grid grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-center gap-3 rounded-lg border p-4">
            <div className="space-y-2">
              <dt className="flex items-center gap-2 font-medium"><GitHubMark className="size-5" />GitHub</dt>
              <dd className="font-mono text-[13px] wrap-anywhere">{source.full_name}</dd>
              <dd className="flex items-center gap-1.5 text-[13px] text-muted-foreground"><GitBranch aria-hidden className="size-3.5 shrink-0" />All of main</dd>
              <dd className="text-[13px] text-muted-foreground">{choice.keepInSync ? 'Gets Scope changes' : 'Stays unchanged'}</dd>
            </div>
            <div aria-hidden className="text-muted-foreground">{choice.keepInSync ? <ArrowLeftRight className="size-5" /> : <ArrowRight className="size-5" />}</div>
            <div className="space-y-2 self-start">
              <dt className="flex items-center gap-2 font-medium"><LockKeyhole aria-hidden className="size-5 text-success-strong" />Scope</dt>
              <dd className="font-mono text-[13px] wrap-anywhere">{setup.owner_handle}/{choice.name}</dd>
              <dd className="text-[13px] font-medium text-success-strong">Starts private</dd>
            </div>
          </dl>
          <label className="flex min-h-11 cursor-pointer items-center gap-3">
            <UsersRound className="size-5 shrink-0" aria-hidden />
            <span className="flex-1 font-medium">Add a Team view <span className="text-sm font-normal text-muted-foreground">· Invite only</span></span>
            <Switch aria-label="Add a Team view" checked={choice.teamView} disabled={pending} onCheckedChange={teamView => change({ teamView })} type="button" />
          </label>
          <details className="group space-y-4" open={error || choice.name.length > 80 ? true : undefined}>
            <summary className="flex min-h-11 cursor-pointer list-none items-center justify-between font-medium [&::-webkit-details-marker]:hidden">Name, sync and agent tools<ChevronDown aria-hidden className="size-4 text-muted-foreground transition-transform group-open:rotate-180" /></summary>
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
            <label className="flex min-h-11 cursor-pointer items-center justify-between gap-4" htmlFor={`${id}-sync`}>
              <span className="font-medium">Keep main in sync, both ways</span>
              <Switch
                checked={choice.keepInSync}
                disabled={pending}
                id={`${id}-sync`}
                onCheckedChange={(keepInSync) => change({ keepInSync, trustedToolsRepo: null })}
                type="button"
              />
            </label>
            {!choice.keepInSync && (
              <label className="flex min-h-11 cursor-pointer items-start gap-3">
                <input type="checkbox" className="mt-0.5 size-4 shrink-0 accent-success" disabled={pending}
                  checked={choice.trustedToolsRepo === source.id}
                  onChange={event => change({ trustedToolsRepo: event.target.checked ? source.id : null })} />
                <span className="space-y-1">
                  <span className="block font-medium">Trust this repo’s agent scripts and links</span>
                  <span className="block text-sm text-muted-foreground">Keep scripts executable and verify links stay inside this repo. First import only.</span>
                </span>
              </label>
            )}
          </details>
          {choice.keepInSync && <p className="flex gap-3 font-medium text-warning-strong"><TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0" />Sync sends changes to GitHub, including files that are private on Scope.</p>}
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
            {pending ? 'Importing…' : 'Import privately'}
          </Button>
        </>
      )}
    </form>
  )
}

function repositoryName(fullName: string) {
  return fullName.slice(fullName.indexOf('/') + 1)
}
