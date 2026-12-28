import { fileURLToPath } from 'node:url'
import { build } from 'vite'

const webRoot = fileURLToPath(new URL('..', import.meta.url))

for (const bundle of [
  {
    entry: '../src/features/code-render/code-render-worker.ts',
    minify: true,
    outDir: '../.output/server/_workers',
    output: {
      chunkFileNames: 'chunks/[name]-[hash].mjs',
      entryFileNames: 'code-render-worker.mjs',
    },
  },
  {
    entry: '../src/features/markdown/draw-markdown-process.ts',
    minify: true,
    outDir: '../.output/server/_markdown',
    output: { codeSplitting: false, entryFileNames: 'draw-markdown-process.mjs' },
  },
  {
    entry: '../src/server/instrumentation.ts',
    minify: false,
    outDir: '../.output/server/_instrumentation',
    output: {
      entryFileNames: 'instrumentation.mjs',
      codeSplitting: false,
    },
  },
]) {
  await build({
    build: {
      copyPublicDir: false,
      emptyOutDir: true,
      minify: bundle.minify,
      outDir: fileURLToPath(new URL(bundle.outDir, import.meta.url)),
      rollupOptions: { output: bundle.output },
      ssr: fileURLToPath(new URL(bundle.entry, import.meta.url)),
      target: 'node24',
    },
    configFile: false,
    logLevel: 'warn',
    root: webRoot,
    ssr: {
      noExternal: true,
    },
  })
}
