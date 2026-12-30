// The notices the image serves (scripts/notices.ts writes them, and its
// --check, the last step of `pnpm check`, compares them with a build). A
// library with no code left in a build isn't named (Radix's separator today).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { LICENSES } from '../scripts/licenses.ts';

const notices = readFileSync(`${LICENSES}THIRD-PARTY-NOTICES.txt`, 'utf8');
const { dependencies } = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8')) as {
  dependencies: Record<string, string>;
};

test('the libraries the interface asks for are there at the versions in package.json', () => {
  const listed = Object.entries(dependencies).filter(([name]) => notices.includes(`\n  ${name} `));
  assert.ok(listed.length > 15, `only ${String(listed.length)} listed`);
  const stale = listed.filter(([name, version]) => !notices.includes(`\n  ${name} ${version}: `));
  assert.deepEqual(stale, []);
});

test('the notices say they are UTF-8, and keep the texts and copyright lines', () => {
  assert.equal(notices.codePointAt(0), 0xfeff);
  for (const words of [
    'Copyright (c) Meta Platforms, Inc. and affiliates.',
    'Copyright (c) 2023 shadcn',
    'Copyright © 2005-2020 Rich Felker, et al.',
    'Permission is hereby granted, free of charge, to any person',
    'Redistribution and use in source and binary forms',
    'Apache License',
  ])
    assert.ok(notices.includes(words), words);
});

test("MilkFlint's own license is the MIT License", () => {
  assert.match(readFileSync(`${LICENSES}LICENSE.txt`, 'utf8'), /^MIT License\n\nCopyright \(c\) 2026 OddBlueDog\n/);
});
