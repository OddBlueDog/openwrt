// The router's web server (uhttpd) sends no Cache-Control, and every file in
// an image carries the build's one pinned time, so a browser keeps a page for
// days without asking (a tenth of the file's age) and, when it does ask, can
// be told "not modified" for a file that changed (the ETag is the file's
// inode, size and time). So nothing that names a build may live in
// index.html: it becomes a loader that is the same in every build, reads
// manifest.json past the cache and loads what it names: the entry bundle,
// its stylesheets, and the bundles worth fetching alongside (Vite's
// modulepreload list). Bundles have content hashes, so keeping them is right.
//
// A loader an earlier build left in a browser's cache reads `js` and `css`
// only: those two stay as they are.

export interface Manifest {
  js: string;
  css: string[];
  preload: string[];
}

const ENTRY = /<script type="module" crossorigin src="([^"]+)"><\/script>/;
const STYLESHEET = /<link rel="stylesheet" crossorigin href="([^"]+)">/g;
const PRELOAD = /[ \t]*<link rel="modulepreload" crossorigin href="([^"]+)">\n?/g;

const LOADER = `<script>
      fetch('/milkflint/manifest.json', { cache: 'no-store' })
        .then(function (r) { return r.json(); })
        .then(function (m) {
          function add(tag, set) {
            var el = document.createElement(tag);
            set(el);
            document.head.appendChild(el);
          }
          m.css.forEach(function (href) {
            add('link', function (l) { l.rel = 'stylesheet'; l.href = href; });
          });
          (m.preload || []).forEach(function (href) {
            add('link', function (l) { l.rel = 'modulepreload'; l.href = href; });
          });
          add('script', function (s) { s.type = 'module'; s.src = m.js; });
        });
    </script>`;

/** Vite's built index.html as the loader page, and the manifest that names what it took out. */
export function stableEntry(built: string): { html: string; manifest: Manifest } {
  const js = ENTRY.exec(built);
  if (js?.[1] === undefined) throw new Error('stableEntry: no entry script in index.html');
  const hrefs = (re: RegExp): string[] => [...built.matchAll(re)].flatMap((m) => (m[1] === undefined ? [] : [m[1]]));
  const manifest = { js: js[1], css: hrefs(STYLESHEET), preload: hrefs(PRELOAD) };
  const html = built.replace(js[0], '').replace(STYLESHEET, '').replace(PRELOAD, '').replace('</head>', `${LOADER}\n  </head>`);
  // a bundle named here would be asked for, by a browser that kept this page, after a build that no longer has it
  if (html.includes('/assets/')) throw new Error('stableEntry: index.html still names a bundle');
  return { html, manifest };
}
