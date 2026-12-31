import fs from 'node:fs'
import { defineConfig, type Plugin } from 'vitest/config'
import vue from '@vitejs/plugin-vue'

// The vendored IIFE points at a map that is not in the repo. Drop that comment
// so Vite does not try to read it. The file on disk stays unchanged.
function mediaChromeWithoutMap(): Plugin {
  return {
    name: 'media-chrome-without-map',
    enforce: 'pre',
    load(id) {
      if (!id.includes('media-chrome-4.2.1/media-chrome.iife.js')) return null
      const code = fs.readFileSync(id, 'utf8').replace(/\/\/# sourceMappingURL=.*\s*$/u, '')
      return { code, map: null }
    },
  }
}

export default defineConfig({ plugins: [mediaChromeWithoutMap(), vue()], server: { host: '127.0.0.1', proxy: { '/api': { target: 'http://127.0.0.1:9876', ws: true } } }, test: { include: ['src/**/*.test.ts'] } })
