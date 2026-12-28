import { tanstackStart } from '@tanstack/react-start/plugin/vite'
import tailwindcss from '@tailwindcss/vite'
import viteReact from '@vitejs/plugin-react'
import { mkdirSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { nitro } from 'nitro/vite'
import { defineConfig, loadEnv, searchForWorkspaceRoot, type Plugin } from 'vite'

const legalDirectory = path.resolve(import.meta.dirname, '../legal')
const clientChunkGraphPath = path.resolve(import.meta.dirname, '.output/client-chunk-graph.json')

export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, import.meta.dirname, '')
  const allowedHost = env.SCOPE_WEB_ALLOWED_HOST?.trim()

  return {
    server: {
      allowedHosts: allowedHost ? [allowedHost] : [],
      fs: { allow: [searchForWorkspaceRoot(import.meta.dirname), legalDirectory, path.resolve(import.meta.dirname, '../crates/scope-api-contract/src/themes.json')] },
      port: 3000,
    },
    worker: { plugins: () => [entitiesWithoutDocument()] },
    environments: {
      client: {
        build: {
          chunkImportMap: true,
          rolldownOptions: {
            output: {
              codeSplitting: {
                includeDependenciesRecursively: false,
                groups: [
                  { name: 'vendor', test: isLibraryWithoutAppImports, tags: ['$initial'], priority: 1 },
                  { name: 'app', tags: ['$initial'] },
                ],
              },
            },
          },
        },
      },
    },
    resolve: {
      alias: {
        '@': path.resolve(import.meta.dirname, './src'),
        '@legal': legalDirectory,
      },
      dedupe: ['react', 'react-dom'],
    },
    plugins: [
      tailwindcss(),
      tanstackStart({
        srcDirectory: 'src',
        server: {
          build: {
            inlineCss: false,
          },
        },
      }),
      viteReact(),
      clientChunkGraph(),
      clientImportMap(),
      nitro({
        compressPublicAssets: {
          brotli: true,
          gzip: true,
        },
        handlers: [{ route: '/assets/**', handler: './src/server/missing-asset.ts' }],
        plugins: ['./src/server/nitro-plugin.ts'],
      }),
    ],
  }
})

function entitiesWithoutDocument(): Plugin {
  return {
    name: 'scope:entities-without-document',
    enforce: 'pre',
    async resolveId(source, importer) {
      if (source !== 'decode-named-character-reference') return
      const resolved = await this.resolve(source, importer, { skipSelf: true })
      return resolved?.id.replace(/index\.dom\.js$/, 'index.js')
    },
  }
}

function isLibraryWithoutAppImports(id: string) {
  return id.includes('/node_modules/')
    && !id.includes('/start-client-core/dist/esm/client/')
    && !id.includes('/react-start-client/')
}

function clientImportMap(): Plugin {
  const id = 'virtual:client-import-map'
  let importMap = ''
  return {
    name: 'scope:client-import-map',
    resolveId: (source) => source === id ? `\0${id}` : undefined,
    load(source) {
      if (source !== `\0${id}`) return
      if (this.environment.mode === 'build' && !importMap) this.error('the client build emitted no import map, so no page could load its scripts')
      return `export default ${JSON.stringify(importMap)}`
    },
    generateBundle: {
      order: 'post',
      handler(_options, bundle) {
        const asset = bundle['importmap.json']
        if (this.environment.name === 'client' && asset?.type === 'asset') importMap = String(asset.source)
      },
    },
  }
}

function clientChunkGraph(): Plugin {
  return {
    name: 'scope:client-chunk-graph',
    applyToEnvironment: (environment) => environment.name === 'client',
    generateBundle(_options, bundle) {
      const chunks = Object.values(bundle).flatMap((output) => output.type === 'chunk'
        ? [{
          fileName: output.fileName,
          isEntry: output.isEntry,
          imports: output.imports,
          dynamicImports: output.dynamicImports,
        }]
        : [])
      mkdirSync(path.dirname(clientChunkGraphPath), { recursive: true })
      writeFileSync(clientChunkGraphPath, JSON.stringify(chunks, null, 2))
    },
  }
}
