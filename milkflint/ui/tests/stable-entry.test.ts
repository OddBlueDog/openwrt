// The entry page the router serves (scripts/stable-entry.ts): the same in
// every build, with everything a build names moved to manifest.json.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { stableEntry } from '../scripts/stable-entry.ts';

const built = (hash: string): string => `<!doctype html>
<html lang="en">
  <head>
    <title>Router</title>
    <script type="module" crossorigin src="/milkflint/assets/index-${hash}.js"></script>
    <link rel="modulepreload" crossorigin href="/milkflint/assets/react-${hash}.js">
    <link rel="modulepreload" crossorigin href="/milkflint/assets/router-${hash}.js">
    <link rel="stylesheet" crossorigin href="/milkflint/assets/index-${hash}.css">
  </head>
  <body>
    <div id="root"></div>
  </body>
</html>
`;

test('two builds make the same entry page: nothing in it names a bundle', () => {
  const a = stableEntry(built('AAAAAAAA'));
  const b = stableEntry(built('BBBBBBBB'));
  assert.equal(a.html, b.html);
  assert.doesNotMatch(a.html, /assets\//);
  assert.match(a.html, /fetch\('\/milkflint\/manifest\.json', \{ cache: 'no-store' \}\)/);
  assert.match(a.html, /<div id="root"><\/div>/);
});

test('the manifest names the entry bundle, its stylesheets and the bundles to fetch alongside', () => {
  assert.deepEqual(stableEntry(built('AAAAAAAA')).manifest, {
    js: '/milkflint/assets/index-AAAAAAAA.js',
    css: ['/milkflint/assets/index-AAAAAAAA.css'],
    preload: ['/milkflint/assets/react-AAAAAAAA.js', '/milkflint/assets/router-AAAAAAAA.js'],
  });
});

test('a page without an entry script, or one Vite wrote another way, stops the build', () => {
  assert.throws(() => stableEntry('<html><head></head></html>'), /no entry script/);
  assert.throws(
    () =>
      stableEntry(built('AAAAAAAA').replace('<link rel="modulepreload" crossorigin', '<link crossorigin rel="modulepreload"')),
    /still names a bundle/,
  );
});
