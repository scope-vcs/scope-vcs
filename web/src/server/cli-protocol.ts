let lastProtocol: { origin: string; version: number; expires: number } | undefined

const probes = new Map<string, Promise<number>>()

export function liveCliProtocol(apiOrigin: string): Promise<number> {
  const pending = probes.get(apiOrigin)
  if (pending) return pending
  const probe = probeProtocol(apiOrigin).finally(() => probes.delete(apiOrigin))
  probes.set(apiOrigin, probe)
  return probe
}

async function probeProtocol(apiOrigin: string): Promise<number> {
  let body: string
  try {
    const response = await fetch(`${apiOrigin}/v1/session`, {
      headers: { authorization: 'Bearer scope_cli_protocol_probe' },
      cache: 'no-store',
      redirect: 'error',
      signal: AbortSignal.timeout(5_000),
    })
    if (response.status !== 426) {
      const transient = response.status >= 500 || response.status === 408 || response.status === 429
      if (!transient && lastProtocol?.origin === apiOrigin) lastProtocol = undefined
      await response.body?.cancel()
      throw new Error(`CLI protocol probe returned HTTP ${response.status}`)
    }
    body = await response.text()
  } catch (error) {
    if (lastProtocol?.origin !== apiOrigin || lastProtocol.expires <= Date.now()) throw error
    return lastProtocol.version
  }

  if (lastProtocol?.origin === apiOrigin) lastProtocol = undefined
  const error: unknown = JSON.parse(body)
  const { code, fields } = (error ?? {}) as {
    code?: unknown
    fields?: { supported_protocol?: unknown }
  }
  const protocol = fields?.supported_protocol
  if (
    code !== 'cli_upgrade_required' ||
    typeof protocol !== 'number' ||
    !Number.isSafeInteger(protocol) ||
    protocol <= 0
  ) {
    throw new Error('The API did not identify its supported CLI protocol')
  }
  lastProtocol = { origin: apiOrigin, version: protocol, expires: Date.now() + 60_000 }
  return protocol
}
