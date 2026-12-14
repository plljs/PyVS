import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import path from 'path';
import fs from 'node:fs';

let pdfBuild = false;
// https://vitejs.dev/config/
export default defineConfig({
  plugins: [react(), {
    name: 'poem-pdf-assets',
    configResolved(config) { pdfBuild = config.command === 'build'; },
    buildStart() {
      if (!pdfBuild) return;
      this.emitFile({type:'asset',fileName:'pdfjs/LICENSE',source:fs.readFileSync(path.resolve(__dirname,'node_modules/pdfjs-dist/LICENSE'))});
      for (const folder of ['cmaps', 'standard_fonts', 'wasm']) {
        const directory = path.resolve(__dirname, 'node_modules/pdfjs-dist', folder);
        for (const name of fs.readdirSync(directory)) {
          const file = path.join(directory, name);
          if (fs.statSync(file).isFile()) this.emitFile({type:'asset',fileName:`pdfjs/${folder}/${name}`,source:fs.readFileSync(file)});
        }
      }
    },
    configureServer(server) {
      server.middlewares.use((request, response, next) => {
        const match = request.url?.match(/^\/pdfjs\/(cmaps|standard_fonts|wasm)\/([a-zA-Z0-9_.-]+)$/);
        if (!match) return next();
        const file = path.resolve(__dirname, 'node_modules/pdfjs-dist', match[1], match[2]);
        if (!fs.existsSync(file) || !fs.statSync(file).isFile()) return next();
        response.setHeader('Content-Type', file.endsWith('.wasm') ? 'application/wasm' : 'application/octet-stream');
        response.end(fs.readFileSync(file));
      });
    },
  }, {
    name: 'poem-language-resources',
    buildStart() {
      for (const locale of ['zh-CN', 'en-US']) {
        const source = path.resolve(__dirname, `src/locales/${locale}.json`);
        const target = path.resolve(__dirname, `../resources/language/${locale}.json`);
        const sourceBytes = fs.readFileSync(source);
        JSON.parse(sourceBytes.toString('utf8'));
        fs.mkdirSync(path.dirname(target), { recursive: true });
        // Windows can reject replacing a file currently memory-mapped by the
        // running GUI (and reports the misleading USER_MAPPED_SECTION error).
        // Avoid touching an already synchronized resource, then retry through
        // a normal write if copyFileSync hits a transient file lock.
        let synchronized = false;
        try {
          synchronized = fs.existsSync(target) && fs.readFileSync(target).equals(sourceBytes);
        } catch { /* treat an unreadable target as out of date */ }
        if (synchronized) continue;
        let lastError: unknown;
        for (let attempt = 0; attempt < 3; attempt += 1) {
          try {
            fs.copyFileSync(source, target);
            lastError = undefined;
            break;
          } catch (error) {
            lastError = error;
          }
        }
        if (lastError) {
          try {
            fs.writeFileSync(target, sourceBytes);
          } catch (error) {
            throw new Error(`无法同步语言资源 ${locale}：${String(error)}`);
          }
        }
      }
    },
    configureServer(server) {
      server.middlewares.use((request, response, next) => {
        const match = request.url?.match(/^\/resources\/language\/(zh-CN|en-US)\.json(?:\?.*)?$/);
        if (!match) return next();
        response.setHeader('Content-Type', 'application/json; charset=utf-8');
        response.end(fs.readFileSync(path.resolve(__dirname, `src/locales/${match[1]}.json`)));
      });
    },
  }],

  // Tauri expects a fixed port, fail if that port is not available
  server: {
    port: 5173,
    strictPort: true,
  },

  // Env variables starting with TAURI_ are exposed to the client
  envPrefix: ['VITE_', 'TAURI_'],

  build: {
    // Keep output compatible with older embedded WebView builds and avoid
    // preserving optional chaining/nullish coalescing in production bundles.
    target: 'es2019',
    rollupOptions: {
      output: {
        onlyExplicitManualChunks: true,
        manualChunks(id) {
          const file = id.replace(/\\/g, '/');
          // Shared CommonJS runtime helpers must not import the application
          // entry back into the lazy syntax-highlighting chunk.
          if (file.includes('commonjsHelpers') || file.includes('commonjs-dynamic-modules') || file.includes('vite/preload-helper')) return 'vendor';
          if (!file.includes('/node_modules/')) return;
          if (file.includes('/refractor/lang/') || file.includes('/highlight.js/lib/languages/')) return;
          if (file.includes('/refractor/') || file.includes('/react-syntax-highlighter/') || file.includes('/prismjs/')) return 'syntax-highlight';
          if (file.includes('/pdfjs-dist/')) return 'pdf-renderer';
          if (file.includes('/lucide-react/')) return 'icons';
          return 'vendor';
        },
      },
    },
    // Don't minify for debug builds
    minify: !process.env.TAURI_DEBUG ? 'esbuild' : false,
    // Produce sourcemaps for debug builds
    sourcemap: !!process.env.TAURI_DEBUG,
  },

  resolve: {
    alias: {
      '@': path.resolve(__dirname, './src'),
    },
  },
});
