import { getCliInstallConnection } from '@/api/client'
import type { CliInstallCommands, CliInstallState, CliPlatform } from '@/api/types'

function buildCliInstallCommands(): CliInstallCommands {
  const baseUrl = getCliInstallConnection()
  return {
    posix: `curl -fsSL ${baseUrl}/install.sh | sh`,
    windows: `irm ${baseUrl}/install.ps1 | iex`,
  }
}

export async function loadCliInstallStateForRequest(): Promise<CliInstallState> {
  const { getRequestHeader } = await import('@tanstack/react-start/server')
  const platformHeader = getRequestHeader('sec-ch-ua-platform')
    ?? getRequestHeader('user-agent')

  return {
    cliInstallCommands: buildCliInstallCommands(),
    initialCliPlatform: detectCliPlatform(platformHeader),
  }
}

function detectCliPlatform(userAgent: string | undefined): CliPlatform {
  return userAgent && /windows|win32|win64/i.test(userAgent)
    ? 'windows'
    : 'posix'
}
