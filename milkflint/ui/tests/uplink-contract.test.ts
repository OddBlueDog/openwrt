// Static contract test: prevents new hardcoded `.interface === 'wan'` or
// `['wan6', 'wan_6', 'wan']` lookups from sneaking into features instead of
// using the shared active-uplink resolver (`ui/src/lib/api/uplinks.ts`).
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { test } from 'node:test';

const SRC_ROOT = new URL('../src', import.meta.url).pathname;

/**
 * Documented allowlist of files that legitimately inspect the literal `'wan'`
 * interface name (the resolver itself, the low-level helper, and SQM's
 * primary-line queue probe). Every feature page/model/api must use
 * `resolveUplinks()` instead.
 */
const ALLOWED_WAN_INTERFACE_LOOKUP = new Set(['lib/api/uplinks.ts', 'lib/api/network.ts', 'features/sqm/api.ts']);

function walk(dir: string): string[] {
  const files: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) files.push(...walk(full));
    else if (/\.(ts|tsx)$/.test(entry.name)) files.push(full);
  }
  return files;
}

test('no feature hardcodes netifd `.interface === "wan"` outside the uplink resolver allowlist', () => {
  const offenders: string[] = [];
  const pattern = /\.interface\s*===\s*['"]wan['"]/;

  for (const file of walk(SRC_ROOT)) {
    const rel = relative(SRC_ROOT, file).replaceAll('\\', '/');
    if (ALLOWED_WAN_INTERFACE_LOOKUP.has(rel)) continue;
    const text = readFileSync(file, 'utf8');
    const lines = text.split('\n');
    lines.forEach((line, idx) => {
      if (pattern.test(line)) {
        offenders.push(`${rel}:${String(idx + 1)}: ${line.trim()}`);
      }
    });
  }

  assert.deepEqual(
    offenders,
    [],
    `Hardcoded .interface === 'wan' lookups bypass Multi-WAN failover and inverted dual-WAN. Use resolveUplinks() instead:\n${offenders.join('\n')}`,
  );
});

test('no feature hardcodes the literal [wan6, wan_6, wan] fallback outside lib/api', () => {
  const offenders: string[] = [];
  const pattern = /\[\s*['"]wan6['"]\s*,\s*['"]wan_6['"]\s*,\s*['"]wan['"]\s*\]/;

  for (const file of walk(SRC_ROOT)) {
    const rel = relative(SRC_ROOT, file).replaceAll('\\', '/');
    if (ALLOWED_WAN_INTERFACE_LOOKUP.has(rel)) continue;
    const text = readFileSync(file, 'utf8');
    if (pattern.test(text)) offenders.push(rel);
  }

  assert.deepEqual(
    offenders,
    [],
    `Hardcoded ['wan6', 'wan_6', 'wan'] ignores Multi-WAN uplinks. Use resolveUplinks() or wanInterfaces() instead:\n${offenders.join('\n')}`,
  );
});
