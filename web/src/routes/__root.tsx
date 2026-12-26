import { scopeBrand } from '@/lib/brand'
import { readPresentationOrigin } from '@/lib/presentation-runtime'
import { forceSignedOut, signedOutPublishableKey } from '@/auth-mode'
import { PersonGuard } from '@/components/redraw-guard'
import { RouteNotFoundPage } from '@/components/route-not-found-page'
import { refetchScriptsThenReloadOnce } from '@/lib/missing-assets'
import { pagePersonScript } from '@/lib/page-person'
import { signedOutClerk } from '@/lib/signed-out-clerk'
import { themeBootScript, useThemeType } from '@/lib/use-theme-type'
import { ClerkProvider } from '@clerk/tanstack-react-start'
import {
  HeadContent,
  Outlet,
  Scripts,
  createRootRoute,
  lazyRouteComponent,
  useRouter,
} from '@tanstack/react-router'
import { Suspense, type ReactNode } from 'react'
import { Toaster } from 'sonner'
import { scopeClerkAppearance } from '../clerk-appearance'
import { ViewerSessionBoundary } from '@/components/viewer-session-boundary'
import '../styles.css'
import fontFaces from '../fonts.css?url'
import commitMono400 from '@fontsource/commit-mono/files/commit-mono-latin-400-normal.woff2?url'
import commitMono500 from '@fontsource/commit-mono/files/commit-mono-latin-500-normal.woff2?url'
import inter from '@fontsource-variable/inter/files/inter-latin-wght-normal.woff2?url'

const description = 'Share just the code you want help with. Contributors propose fixes. You decide what to merge.'
const preloadedFonts = [inter, commitMono400, commitMono500]

const AccountAppearance = lazyRouteComponent(() => import('@/features/appearance/appearance'), 'AccountAppearance')

const AnalyticsRoot = lazyRouteComponent(() => import('@/analytics/analytics-root'), 'AnalyticsRoot')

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
        content: description,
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
        content: description,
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
        content: description,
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
      data-presentation-origin={readPresentationOrigin() ?? undefined}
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
            __html: themeBootScript + refetchScriptsThenReloadOnce + pagePersonScript,
          }}
        />
      </head>
      <body>
        <PersonGuard />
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
          <Suspense fallback={null}><AccountAppearance /></Suspense>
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
