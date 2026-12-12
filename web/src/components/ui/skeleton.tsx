import { cn } from '@/lib/utils'
import type { ComponentProps } from 'react'

const TEXT_SIZE = {
  body: 'h-5 py-0.5',
  heading: 'h-[30px] py-1 sm:h-9',
  meta: 'h-4 py-0.5',
  title: 'h-6 py-0.5',
} as const

const TEXT_WIDTH = {
  long: '32ch',
  medium: '20ch',
  short: '12ch',
  tiny: '4ch',
  xlong: '48ch',
} as const

export type TextSkeletonLength = keyof typeof TEXT_WIDTH

export function TextSkeleton({
  className,
  length = 'medium',
  size = 'body',
  ...props
}: Omit<ComponentProps<'span'>, 'style'> & {
  length?: TextSkeletonLength
  size?: keyof typeof TEXT_SIZE
}) {
  return (
    <span
      aria-hidden="true"
      className={cn(
        'scope-skeleton block max-w-full rounded-md bg-muted bg-clip-content',
        TEXT_SIZE[size],
        className,
      )}
      data-skeleton-kind="text"
      data-slot="skeleton"
      style={{ width: TEXT_WIDTH[length] }}
      {...props}
    />
  )
}

export function BlockSkeleton({
  className,
  ...props
}: Omit<ComponentProps<'div'>, 'style'>) {
  return (
    <div
      aria-hidden="true"
      className={cn('scope-skeleton max-w-full rounded-md bg-muted', className)}
      data-skeleton-kind="block"
      data-slot="skeleton"
      {...props}
    />
  )
}

const LINE_WIDTH = {
  long: '85%',
  medium: '65%',
  short: '45%',
} as const

export type LineSkeletonLength = keyof typeof LINE_WIDTH

export function LineSkeleton({
  className,
  length = 'medium',
  ...props
}: Omit<ComponentProps<'span'>, 'style'> & {
  length?: LineSkeletonLength
}) {
  return (
    <span
      aria-hidden="true"
      className={cn(
        'scope-skeleton block h-3 max-w-full rounded-md bg-muted',
        className,
      )}
      data-skeleton-kind="line"
      data-slot="skeleton"
      style={{ width: LINE_WIDTH[length] }}
      {...props}
    />
  )
}
