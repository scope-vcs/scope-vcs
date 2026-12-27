import { getCliInstallConnection } from '@/api/client'
import { cliPlatformFor } from '@/api/cli-platform'
import type { CliInstallCommands, CliInstallState } from '@/api/types'

function buildCliInstallCommands(): CliInstallCommands {
  const baseUrl = getCliInstallConnection()
  return {
    posix: `curl -fsSL ${baseUrl}/install.sh | sh`,
    windows: `irm ${baseUrl}/install.ps1 | iex`,
  }
}

export async function loadCliInstallStateForRequest(): Promise<CliInstallState> {
  const { getRequestHeader } = await import('@tanstack/react-start/server')

  return {
    cliInstallCommands: buildCliInstallCommands(),
    initialCliPlatform: cliPlatformFor(getRequestHeader),
  }
}
