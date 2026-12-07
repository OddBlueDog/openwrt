import { fileURLToPath, URL } from 'node:url';
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig, type Plugin } from 'vite';
import { themeCss } from './src/theme/css.ts';
import { themes } from './src/theme/themes/index.ts';

/**
 * The router's web server (uhttpd) can't send cache headers, so browsers may
 * keep an old index.html after a firmware update and ask for bundles that no
 * longer exist. Instead, index.html becomes a loader that never changes: it
 * reads manifest.json (fetched with cache: 'no-store') and loads the bundle
 * it names. The bundles have content hashes, so caching them is fine.
 */
function stableEntry(): Plugin {
  return {
    name: 'milkflint-stable-entry',
    apply: 'build',
    enforce: 'post',
    generateBundle(_options, bundle) {
      const html = bundle['index.html'];
      if (html?.type !== 'asset' || typeof html.source !== 'string') return;
      const js = /<script type="module" crossorigin src="([^"]+)"><\/script>/.exec(html.source);
      const css = [...html.source.matchAll(/<link rel="stylesheet" crossorigin href="([^"]+)">/g)].map((m) => m[1]);
      if (js?.[1] === undefined) throw new Error('stableEntry: no entry script in index.html');
      this.emitFile({ type: 'asset', fileName: 'manifest.json', source: JSON.stringify({ js: js[1], css }) });
      const loader = `<script>
      fetch('/milkflint/manifest.json', { cache: 'no-store' })
        .then(function (r) { return r.json(); })
        .then(function (m) {
          m.css.forEach(function (href) {
            var l = document.createElement('link');
            l.rel = 'stylesheet';
            l.href = href;
            document.head.appendChild(l);
          });
          var s = document.createElement('script');
          s.type = 'module';
          s.src = m.js;
          document.head.appendChild(s);
        });
    </script>`;
      html.source = html.source
        .replace(js[0], '')
        .replace(/<link rel="stylesheet" crossorigin href="[^"]+">/g, '')
        .replace('</head>', `${loader}\n  </head>`);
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
  plugins: [themeStyles(), react(), tailwindcss(), ...(mode === 'demo' ? [demoEntry()] : [stableEntry(), benchDevEndpoint()])],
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
