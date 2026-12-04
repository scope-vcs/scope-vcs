import {
  loadRepoDependenciesForRequest,
  loadRepoDependencyClosureForRequest,
  loadRepoDependencyFileForRequest,
} from '@/api/repo-detail'
import { parseRepoParams } from '@/api/repo-params'
import { parseRepoDependencyFileInput } from '@/api/request-inputs'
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
