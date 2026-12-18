export const sharedLayoutComponents = ['clone', 'projection'] as const
export type SharedLayoutComponentName = typeof sharedLayoutComponents[number]

export function isSharedLayoutComponent(name: string): name is SharedLayoutComponentName {
  return (sharedLayoutComponents as readonly string[]).includes(name)
}
