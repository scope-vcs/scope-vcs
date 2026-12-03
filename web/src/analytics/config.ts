export type AnalyticsEnvironment = 'production' | 'test'

export type AnalyticsRuntimeConfig = {
  environment: AnalyticsEnvironment
  release: string | null
}

export function parseAnalyticsRuntimeConfig(value: unknown): AnalyticsRuntimeConfig | null {
  if (value === null) return null
  if (!isRecord(value)) return null

  const { environment, release } = value
  if (
    (environment !== 'production' && environment !== 'test') ||
    (release !== null && typeof release !== 'string')
  ) {
    return null
  }

  return { environment, release }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}
