export const TEMPORARY_FAILURE_HEADER = 'x-scope-temporary-failure'

export class TemporaryFailureError extends Error {
  constructor(message = 'Scope is temporarily unavailable.') {
    super(message)
    this.name = 'TemporaryFailureError'
  }
}
