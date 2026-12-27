import type { CliPlatform } from './types'

export function cliPlatformFor(header: (name: string) => string | null | undefined): CliPlatform {
  return /windows|win32|win64/i.test(header('sec-ch-ua-platform') ?? header('user-agent') ?? '') ? 'windows' : 'posix'
}
