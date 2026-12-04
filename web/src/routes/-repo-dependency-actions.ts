import {
  loadRepoDependenciesForRequest,
  loadRepoDependencyClosureForRequest,
  loadRepoDependencyFileForRequest,
  loadRepoDependencyProjectionsForRequest,
  loadRepoDependencyReachabilityForRequest,
  loadRepoRequestDependenciesForRequest,
  loadRepoDependencyWhatIfForRequest,
} from '@/api/repo-detail'
import { parseRepoParams } from '@/api/repo-params'
import {
  parseRepoDependencyFileInput,
  parseRepoDependencyReachabilityInput,
  parseRepoDependencyWhatIfInput,
  parseRepoRequestDependencyDiffInput,
} from '@/api/request-inputs'
import { createServerFn } from '@tanstack/react-start'
import { getRequest } from '@tanstack/react-start/server'

export const loadRepositoryDependencies = createServerFn({ method: 'GET' })
  .validator(parseRepoParams)
  .handler(({ data }) => loadRepoDependenciesForRequest(data, getRequest().signal))

export const loadRepositoryDependencyFile = createServerFn({ method: 'GET' })
  .validator(parseRepoDependencyFileInput)
  .handler(({ data }) => loadRepoDependencyFileForRequest(data, getRequest().signal))

export const loadRepositoryDependencyClosure = createServerFn({ method: 'GET' })
  .validator(parseRepoParams)
  .handler(({ data }) => loadRepoDependencyClosureForRequest(data, getRequest().signal))

export const loadRepositoryDependencyProjections = createServerFn({ method: 'GET' })
  .validator(parseRepoParams)
  .handler(({ data }) => loadRepoDependencyProjectionsForRequest(data, getRequest().signal))

export const loadRepositoryDependencyReachability = createServerFn({ method: 'GET' })
  .validator(parseRepoDependencyReachabilityInput)
  .handler(({ data }) => loadRepoDependencyReachabilityForRequest(data, getRequest().signal))

export const loadRepositoryDependencyWhatIf = createServerFn({ method: 'POST' })
  .validator(parseRepoDependencyWhatIfInput)
  .handler(({ data }) => loadRepoDependencyWhatIfForRequest(data, getRequest().signal))

export const loadRepositoryRequestDependencies = createServerFn({ method: 'GET' })
  .validator(parseRepoRequestDependencyDiffInput)
  .handler(({ data }) => loadRepoRequestDependenciesForRequest(data, getRequest().signal))
