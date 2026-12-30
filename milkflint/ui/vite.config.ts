import { readdirSync, readFileSync } from 'node:fs';
import { fileURLToPath, URL } from 'node:url';
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig, type Plugin } from 'vite';
import { LICENSES } from './scripts/licenses.ts';
import { stableEntry } from './scripts/stable-entry.ts';
import { indexModule, localeModule, LOCALES_DIR, localeTags, namespaceFiles } from './scripts/locales.ts';
import { themeCss } from './src/theme/css.ts';
import { themes } from './src/theme/themes/index.ts';

/**
 * index.html as a loader that is the same in every build, and manifest.json
 * naming the bundles it loads: see scripts/stable-entry.ts for why.
 */
function stableEntryPage(): Plugin {
  return {
    name: 'milkflint-stable-entry',
    apply: 'build',
    enforce: 'post',
    generateBundle(_options, bundle) {
      const page = bundle['index.html'];
      if (page?.type !== 'asset' || typeof page.source !== 'string') return;
      const { html, manifest } = stableEntry(page.source);
      this.emitFile({ type: 'asset', fileName: 'manifest.json', source: JSON.stringify(manifest) });
      page.source = html;
    },
  };
}

/**
 * The themes as CSS custom properties, written from src/theme/themes at build
 * time (main.tsx imports virtual:milkflint-themes.css). Editing a theme file
 * restarts the dev server, as the config depends on it. The browser tests use
 * it too (vitest.config.ts).
 */
export function themeStyles(): Plugin {
  const id = 'virtual:milkflint-themes.css';
  const resolved = `\0${id}`;
  return {
    name: 'milkflint-themes',
    resolveId: (source) => (source === id ? resolved : undefined),
    load: (loaded) => (loaded === resolved ? themeCss(themes) : undefined),
  };
}

/**
 * The interface's texts (src/locales/<tag>/<namespace>.json) as modules:
 * virtual:milkflint-locales has English inline and a loader for each other
 * language, virtual:milkflint-locale/<tag> one language's every namespace in
 * one chunk (scripts/locales.ts). A change to a text file reloads the page in
 * development. The browser tests use it too (vitest.config.ts).
 */
export function localeTexts(): Plugin {
  const index = 'virtual:milkflint-locales';
  const one = 'virtual:milkflint-locale/';
  return {
    name: 'milkflint-locales',
    resolveId: (source) => (source === index || source.startsWith(one) ? `\0${source}` : undefined),
    load(id) {
      if (!id.startsWith('\0virtual:milkflint-locale')) return undefined;
      for (const tag of localeTags()) for (const ns of namespaceFiles(tag)) this.addWatchFile(`${LOCALES_DIR}${tag}/${ns}.json`);
      if (id === `\0${index}`) return indexModule({ inline: false });
      const tag = id.slice(`\0${one}`.length);
      if (!localeTags().includes(tag)) throw new Error(`no texts for ${tag} in src/locales`);
      return localeModule(tag);
    },
    configureServer(server) {
      server.watcher.add(LOCALES_DIR);
      const changed = (file: string): void => {
        if (!file.startsWith(LOCALES_DIR) || !file.endsWith('.json')) return;
        for (const id of [`\0${index}`, ...localeTags().map((t) => `\0${one}${t}`)]) {
          const mod = server.moduleGraph.getModuleById(id);
          if (mod !== undefined) server.moduleGraph.invalidateModule(mod);
        }
        server.ws.send({ type: 'full-reload' });
      };
      server.watcher.on('add', changed);
      server.watcher.on('change', changed);
      server.watcher.on('unlink', changed);
    },
  };
}

/**
 * Development only: a stand-in for the test bench's internet load endpoint,
 * so a development run's downloads and uploads stay on this machine
 * instead of loading the internet line. /__bench_dev/down?bytes=N sends N bytes,
 * /__bench_dev/up takes what it's sent, /__bench_dev/ping answers at once.
 * A QEMU test VM reaches it too, at 10.0.2.2 (QEMU's address for its host), so
 * traffic from its pretend devices goes through its WAN and Smart Queue.
 */
function benchDevEndpoint(): Plugin {
  const chunk = Buffer.alloc(64 * 1024, 0x5a);
  return {
    name: 'milkflint-bench-dev-endpoint',
    apply: 'serve',
    configureServer(server) {
      server.middlewares.use('/__bench_dev', (req, res) => {
        res.setHeader('Cache-Control', 'no-store');
        res.setHeader('Access-Control-Allow-Origin', '*');
        res.setHeader('Timing-Allow-Origin', '*');
        const url = new URL(req.url ?? '/', 'http://localhost');
        if (url.pathname === '/down') {
          const asked = Number(url.searchParams.get('bytes') ?? 0);
          let left = Number.isFinite(asked) ? Math.min(50_000_000, Math.max(0, asked)) : 0;
          res.writeHead(200, { 'Content-Type': 'application/octet-stream', 'Content-Length': String(left) });
          const more = (): void => {
            while (left > 0) {
              const n = Math.min(left, chunk.length);
              left -= n;
              if (!res.write(chunk.subarray(0, n))) {
                res.once('drain', more);
                return;
              }
            }
            res.end();
          };
          req.on('close', () => {
            left = 0;
          });
          more();
        } else if (url.pathname === '/up') {
          let bytes = 0;
          req.on('data', (d: Buffer) => {
            bytes += d.length;
          });
          req.on('end', () => {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ bytes }));
          });
        } else {
          res.writeHead(204);
          res.end();
        }
      });
    },
  };
}

/**
 * The demo (`pnpm build:demo`, mode "demo"): the same app with a pretend
 * router in the browser (src/demo), served from /demo/ on the packages site.
 * Its page starts at src/demo/entry.ts, and forgets what an earlier visit
 * kept (the theme, the scheme) before it paints, so every load starts over.
 */
function demoEntry(): Plugin {
  return {
    name: 'milkflint-demo-entry',
    // the licences About this router links to
    generateBundle() {
      for (const file of readdirSync(LICENSES))
        this.emitFile({ type: 'asset', fileName: `licenses/${file}`, source: readFileSync(`${LICENSES}${file}`) });
    },
    // before Vite reads the page's entry script
    transformIndexHtml: {
      order: 'pre',
      handler(html) {
        const forget = `<script>
      try {
        Object.keys(localStorage).forEach(function (k) { if (k.indexOf('milkflint.') === 0) localStorage.removeItem(k); });
      } catch (e) {}
    </script>`;
        return html
          .replace('src="/src/main.tsx"', 'src="/src/demo/entry.ts"')
          .replace('href="/milkflint/favicon.svg"', 'href="/demo/favicon.svg"')
          .replace('<title>Router</title>', `<title>MilkFlint demo</title>\n    ${forget}`);
      },
    },
  };
}

// The router serves the app from /www/milkflint/ (index page /milkflint.html).
// In development, `pnpm dev` runs it locally and forwards the router API
// (/ubus) and LuCI to a test router or VM: MILKFLINT_VM.
const vm = process.env['MILKFLINT_VM'] ?? 'http://127.0.0.1:8088';

export default defineConfig(({ mode }) => ({
  base: mode === 'demo' ? '/demo/' : '/milkflint/',
  plugins: [
    themeStyles(),
    localeTexts(),
    react(),
    tailwindcss(),
    ...(mode === 'demo' ? [demoEntry()] : [stableEntryPage(), benchDevEndpoint()]),
  ],
  resolve: {
    alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) },
  },
  server: {
    port: 5288,
    strictPort: true,
    proxy: {
      '/ubus': { target: vm, changeOrigin: true },
      '/cgi-bin': { target: vm, changeOrigin: true },
      '/luci-static': { target: vm, changeOrigin: true },
      // license texts (/www/licenses), linked from the AdGuard Home and banIP pages
      '/licenses': { target: vm, changeOrigin: true },
      // the test bench's latency probe: the router's own web server, not this one
      '/milkflint/bench-ping': { target: vm, changeOrigin: true },
    },
  },
  build: {
    outDir: mode === 'demo' ? 'dist-demo' : 'dist',
    assetsDir: 'assets',
    target: 'es2022',
    sourcemap: false,
    chunkSizeWarningLimit: 700,
  },
}));
