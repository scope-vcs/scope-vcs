import { scopeBrand } from '@/lib/brand'
import { forceSignedOut, signedOutPublishableKey } from '@/auth-mode'
import { RouteNotFoundPage } from '@/components/route-not-found-page'
import { signedOutClerk } from '@/lib/signed-out-clerk'
import { themeBootScript, useThemeType } from '@/lib/use-theme-type'
import { ClerkProvider } from '@clerk/tanstack-react-start'
import {
  HeadContent,
  Outlet,
  Scripts,
  createRootRoute,
  useRouter,
} from '@tanstack/react-router'
import { lazy, Suspense, type ReactNode } from 'react'
import { Toaster } from 'sonner'
import { scopeClerkAppearance } from '../clerk-appearance'
import { ViewerSessionBoundary } from '@/components/viewer-session-boundary'
import { useRequestTabLaunch } from '@/features/requests/workspace/use-request-tab-launch'
import '../styles.css'
import fontFaces from '../fonts.css?url'
import commitMono400 from '@fontsource/commit-mono/files/commit-mono-latin-400-normal.woff2?url'
import commitMono500 from '@fontsource/commit-mono/files/commit-mono-latin-500-normal.woff2?url'
import inter from '@fontsource-variable/inter/files/inter-latin-wght-normal.woff2?url'

const preloadedFonts = [inter, commitMono400, commitMono500]

const AnalyticsRoot = lazy(() => import('@/analytics/analytics-root').then(
  ({ AnalyticsRoot: component }) => ({ default: component }),
))

export const Route = createRootRoute({
  head: () => ({
    links: [
      {
        rel: 'icon',
        type: 'image/svg+xml',
        href: scopeBrand.favicon,
      },
      { rel: 'icon', type: 'image/png', sizes: '32x32', href: scopeBrand.faviconPng },
      { rel: 'apple-touch-icon', sizes: '180x180', href: scopeBrand.touchIcon },
      { rel: 'manifest', href: '/manifest.webmanifest' },
      { rel: 'stylesheet', href: fontFaces },
      ...preloadedFonts.map((href) => ({
        rel: 'preload',
        as: 'font',
        type: 'font/woff2',
        crossOrigin: 'anonymous' as const,
        href,
      })),
    ],
    meta: [
      { charSet: 'utf-8' },
      {
        name: 'viewport',
        content: 'width=device-width, initial-scale=1',
      },
      {
        title: 'Scope',
      },
      {
        name: 'description',
        content: 'Permissioned source-control projections.',
      },
      {
        property: 'og:type',
        content: 'website',
      },
      {
        property: 'og:site_name',
        content: 'Scope',
      },
      {
        property: 'og:title',
        content: 'Scope',
      },
      {
        property: 'og:description',
        content: 'Permissioned source-control projections.',
      },
      {
        property: 'og:image',
        content: `https://scopevcs.com${scopeBrand.social}`,
      },
      {
        property: 'og:image:width',
        content: '1200',
      },
      {
        property: 'og:image:height',
        content: '630',
      },
      {
        property: 'og:image:alt',
        content: 'Scope',
      },
      {
        name: 'twitter:card',
        content: 'summary_large_image',
      },
      {
        name: 'twitter:title',
        content: 'Scope',
      },
      {
        name: 'twitter:description',
        content: 'Permissioned source-control projections.',
      },
      {
        name: 'twitter:image',
        content: `https://scopevcs.com${scopeBrand.social}`,
      },
      {
        name: 'twitter:image:alt',
        content: 'Scope',
      },
    ],
  }),
  notFoundComponent: RouteNotFoundPage,
  component: RootComponent,
})

function RootComponent() {
  useRequestTabLaunch()
  return (
    <RootDocument>
      <Outlet />
    </RootDocument>
  )
}

function ThemeToaster() {
  const theme = useThemeType()
  return <Toaster position="bottom-right" richColors theme={theme} />
}

function RootDocument({ children }: { children: ReactNode }) {
  const nonce = useRouter().options.ssr?.nonce
  return (
    <html
      className="dark"
      lang="en"
      style={{ colorScheme: 'dark' }}
      suppressHydrationWarning
    >
      <head>
        <HeadContent />
        <script
          nonce={nonce}
          dangerouslySetInnerHTML={{
            __html: themeBootScript,
          }}
        />
      </head>
      <body>
        <ClerkProvider
          appearance={scopeClerkAppearance}
          nonce={nonce}
          {...(forceSignedOut
            ? {
                Clerk: signedOutClerk,
                publishableKey: signedOutPublishableKey,
              }
            : {})}
        >
          <ViewerSessionBoundary />
          {children}
          <Suspense fallback={null}>
            <AnalyticsRoot />
          </Suspense>
          <ThemeToaster />
          <Scripts />
        </ClerkProvider>
      </body>
    </html>
  )
}
