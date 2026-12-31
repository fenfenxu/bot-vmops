// Builds the review viewer's offline Video.js bundle.
// Run from web/: node videojs-vendor-build.mjs
//
// loadLocale() dynamically imports every built-in language. The review page
// cannot fetch those chunks (CSP, inline script). zh-CN is registered up front,
// and English is the built-in fallback, so the lazy loader is replaced with a
// no-op. The default video and audio skins stay intact.
import { createRequire } from 'node:module'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const require = createRequire(import.meta.url)
const esbuild = require('esbuild')
const here = path.dirname(fileURLToPath(import.meta.url))
const outfile = path.resolve(here, '../src/vendor/videojs-html-10.3.0/videojs-html.js')

await esbuild.build({
  absWorkingDir: here,
  entryPoints: ['videojs-vendor-entry.js'],
  bundle: true,
  format: 'iife',
  minify: true,
  legalComments: 'none',
  outfile,
  plugins: [{
    name: 'stub-videojs-locale-loader',
    setup(build) {
      build.onLoad({ filter: /[/\\]i18n[/\\]load-locale\.js$/ }, () => ({
        loader: 'js',
        contents: 'export async function loadLocale() { return undefined }\n',
      }))
    },
  }],
})
