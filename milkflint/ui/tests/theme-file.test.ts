// Themes as files (src/theme/file.ts): what's exported reads back the same,
// and a file from a stranger is taken only when it holds a custom theme and
// nothing else.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { themeCss } from '@/theme/css';
import { type CustomTheme, EDITABLE, MAX_CUSTOM, NAME_MAX, parseSettings, resolveCustom } from '@/theme/custom';
import { exportName, exportTheme, MAX_FILE_BYTES, placeTheme, readThemeFile } from '@/theme/file';
import { themes } from '@/theme/themes';

const sea: CustomTheme = {
  id: 'custom-sea-breeze-2',
  name: 'Sea breeze “ünïcode” 🌊',
  base: 'okabe-ito',
  colors: { light: { primary: '#0a5f8e', card: '#ffffff' }, dark: { 'chart-6': '#ffe100' } },
};

/** The file with some of it changed. */
function file(theme: Record<string, unknown> = {}, top: Record<string, unknown> = {}): string {
  const { name, base, colors } = sea;
  return JSON.stringify({ format: 'milkflint-theme', version: 1, theme: { name, base, colors, ...theme }, ...top });
}

function refusal(text: string): string {
  const read = readThemeFile(text, themes);
  assert.ok(!read.ok, `should be refused: ${text.slice(0, 200)}`);
  return read.error;
}

test('export then import gives the same theme back', () => {
  const everything = Object.fromEntries(EDITABLE.map((t, i) => [t, `#${i.toString(16).padStart(6, '0')}`]));
  for (const theme of [
    sea,
    { ...sea, id: 'custom-all', name: 'x'.repeat(NAME_MAX), colors: { light: everything, dark: everything } },
    { ...sea, id: 'custom-plain', name: 'Plain', colors: { light: {}, dark: {} } },
  ]) {
    const text = exportTheme(theme);
    assert.ok(text.length < MAX_FILE_BYTES / 4, 'the cap leaves plenty of room');
    const read = readThemeFile(text, themes);
    assert.ok(read.ok);
    const { name, base, colors } = theme;
    assert.deepEqual(read.value, { name, base, colors });
    const placed = placeTheme(read.value, []);
    assert.ok(placed.ok);
    // and the router's reply reads it as it was written
    assert.deepEqual(parseSettings({ theme: null, custom: [placed.value] }).custom, [placed.value]);
  }
  assert.equal(exportName(sea), 'milkflint-theme-sea-breeze-2.json');
});

test('every built-in theme can be the base of an imported one', () => {
  for (const t of themes) assert.ok(readThemeFile(file({ base: t.id }), themes).ok, t.id);
});

test('a file that isn’t a theme is refused, and says why', () => {
  assert.match(refusal('{ "format": '), /isn’t valid JSON/);
  assert.match(refusal(''), /isn’t valid JSON/);
  for (const other of ['null', '[]', '"milkflint-theme"', '{}', '{"format":"milkflint-priorities","version":1}'])
    assert.match(refusal(other), /isn’t a MilkFlint theme/);
  for (const version of [2, 0, '1', null]) assert.match(refusal(file({}, { version })), /newer version/);
  for (const theme of [undefined, null, [], 'sea']) assert.match(refusal(file({}, { theme })), /no theme in it/);
  for (const colors of [undefined, null, [], 'red']) assert.match(refusal(file({ colors })), /no theme in it/);
  assert.match(refusal(file({ colors: { light: ['#ffffff'] } })), /light colours/);
  assert.match(refusal(file({ colors: { light: null } })), /light colours/);
});

test('a file over the size cap is refused before it’s parsed', () => {
  assert.match(refusal(`${file()}${' '.repeat(MAX_FILE_BYTES)}`), /too big/);
  assert.match(refusal('['.repeat(MAX_FILE_BYTES + 1)), /too big/);
});

test('a name or a base out of bounds is refused', () => {
  for (const name of ['', '   ', 'x'.repeat(NAME_MAX + 1), 'a\u0000b', 'a\nb', '\ud800', 5, null, undefined])
    assert.match(refusal(file({ name })), /name/, JSON.stringify(name));
  for (const base of ['', 'Plain Milk!', "x'] {} body { display: none }", 5, undefined])
    assert.match(refusal(file({ base })), /which built-in theme/);
  assert.match(refusal(file({ base: 'oat-milk' })), /“oat-milk”, which this version/);
  assert.match(refusal(file({ base: 'custom-sea' })), /“custom-sea”, which this version/);
});

test('only known colours in #rrggbb get in: nothing in a file can write CSS or HTML', () => {
  for (const token of ['scrim', 'not-a-token', 'primary: red; --x', '</style><script>', 'constructor'])
    assert.match(refusal(file({ colors: { light: { [token]: '#ffffff' }, dark: {} } })), /isn’t a colour a theme can change/);
  // __proto__ as a key of its own, as JSON.parse makes it
  assert.match(refusal(file().replace('"primary"', '"__proto__"')), /isn’t a colour a theme can change/);
  for (const value of [
    'red',
    '#fff',
    '#ffffff80',
    '#ffffff;} body{display:none',
    '#ffffff\n',
    'url(//evil.example/x)',
    'var(--card)',
    '</style><script>alert(1)</script>',
    16_777_215,
    ['#ffffff'],
    null,
  ])
    assert.match(refusal(file({ colors: { light: {}, dark: { card: value } } })), /colours are written like/);
  // a long value isn't said back whole
  assert.ok(refusal(file({ colors: { dark: { card: 'x'.repeat(5000) } } })).length < 200);
});

test('what gets in is built afresh: other keys stay out, and markup in a name never reaches the CSS', () => {
  const read = readThemeFile(file({ id: 'custom-other', name: '</style><b>', css: 'x', schemes: {} }, { theme2: 1 }), themes);
  assert.ok(read.ok);
  assert.deepEqual(Object.keys(read.value).sort(), ['base', 'colors', 'name']);
  const placed = placeTheme(read.value, []);
  assert.ok(placed.ok);
  assert.equal(placed.value.id, 'custom-style-b');
  assert.ok(!themeCss([resolveCustom(placed.value, themes)], { root: false }).includes('<'));
});

test('a clashing id gets a new one, and the theme that had it stays', () => {
  const { name, base, colors } = sea;
  const existing = [
    { ...sea, id: 'custom-sea', name: 'Sea' },
    { ...sea, id: 'custom-sea-2', name: 'Sea' },
  ];
  const placed = placeTheme({ name: 'Sea', base, colors: { ...colors, dark: {} } }, existing);
  assert.ok(placed.ok);
  assert.equal(placed.value.id, 'custom-sea-3');
  // the very same theme again isn't a second copy
  const again = placeTheme({ name, base, colors }, [sea]);
  assert.ok(!again.ok);
  assert.match(again.error, /already on this router/);
});

test('a full router takes no more', () => {
  const full = Array.from({ length: MAX_CUSTOM }, (_, i) => ({ ...sea, id: `custom-t${String(i)}`, name: `T${String(i)}` }));
  const { name, base, colors } = sea;
  const placed = placeTheme({ name, base, colors }, full);
  assert.ok(!placed.ok);
  assert.match(placed.error, /24 themes of your own.*Delete one first/);
  assert.ok(placeTheme({ name, base, colors }, full.slice(1)).ok);
});
