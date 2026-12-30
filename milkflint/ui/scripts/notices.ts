// pnpm notices: the copyright notices and licences of the libraries MilkFlint
// is built with, in one file, THIRD-PARTY-NOTICES.txt. The image serves it at
// /licenses/milkflint/, and About this router links to it.
// MIT, ISC and BSD licences ask for them with every copy, built ones
// too, and the build strips the comments that carried them.
//
// `pnpm notices --check` only compares, and fails if the file is out of date:
// `pnpm check` runs it, and so does rust/check.sh.
//
// What's listed is what's shipped: the packages whose code is left in a build
// of the interface, the crates in the two router programs, and what Rust links
// into those (its standard library, musl). The texts are the packages' own, or
// scripts/notices/ where a package comes without one.
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'vite';
import { LICENSES } from './licenses.ts';

const UI = fileURLToPath(new URL('../', import.meta.url));
const RUST = fileURLToPath(new URL('../../rust/', import.meta.url));
const EXTRA = fileURLToPath(new URL('notices/', import.meta.url));
const NOTICES = `${LICENSES}THIRD-PARTY-NOTICES.txt`;
const ROUTER = 'aarch64-unknown-linux-musl';

interface Component {
  readonly name: string;
  readonly version: string;
  readonly licence: string;
  readonly texts: readonly string[];
}

function byName(a: Component, b: Component): number {
  const name = a.name.localeCompare(b.name, 'en');
  return name === 0 ? a.version.localeCompare(b.version, 'en', { numeric: true }) : name;
}
const extra = (name: string): string => readFileSync(`${EXTRA}${name}.txt`, 'utf8');

/** What each licence's text says, to be sure the file found is the licence. */
const SAYS: readonly (readonly [licence: string, words: RegExp])[] = [
  ['MIT', /Permission is hereby granted, free of charge/],
  ['ISC', /Permission to use, copy, modify, and\/or distribute|Permission to use, copy, modify, and distribute/],
  ['BSD', /Redistribution and use in source and binary forms/],
  ['Zlib', /provided 'as-is'/],
  ['Unicode', /UNICODE LICENSE/i],
  ['Unlicense', /free and unencumbered software/],
  ['0BSD', /Permission to use, copy, modify, and\/or distribute/],
  ['Apache', /Apache License/],
];

/** The licence texts in a package's folder: under MIT where there's a choice. */
function textsIn(dir: string, name: string, licence: string): string[] {
  const all = readdirSync(dir).filter((f) => /^(?:un)?licen[cs]e|^copying|^notice/i.test(f));
  const mit = all.filter((f) => /mit/i.test(f));
  const files = mit.length > 0 ? all.filter((f) => /mit|unicode|^notice/i.test(f)) : all;
  const own = `${EXTRA}${name}.txt`;
  const texts =
    files.length > 0 ? files.sort().map((f) => readFileSync(join(dir, f), 'utf8')) : existsSync(own) ? [extra(name)] : [];
  const said = SAYS.filter(([id, words]) => licence.includes(id) && texts.some((t) => words.test(t)));
  if (said.length === 0)
    throw new Error(`${name}: no text of its licence (${licence}) in ${dir}: add scripts/notices/${name}.txt`);
  return texts;
}

function npmPackage(dir: string): Component {
  const about = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8')) as {
    name: string;
    version: string;
    license?: string;
  };
  const licence = about.license ?? '';
  return { name: about.name, version: about.version, licence, texts: textsIn(dir, about.name, licence) };
}

/** The packages with code left in a build of the interface. */
async function webPackages(): Promise<Component[]> {
  const dirs = new Set<string>();
  await build({
    root: UI,
    configFile: `${UI}vite.config.ts`,
    logLevel: 'error',
    build: { write: false },
    plugins: [
      {
        name: 'milkflint-notices',
        generateBundle(_options, bundle) {
          for (const chunk of Object.values(bundle)) {
            if (chunk.type !== 'chunk') continue;
            for (const [id, module] of Object.entries(chunk.modules)) {
              const dir = /^.*\/node_modules\/(?:@[^/]+\/)?[^/]+/.exec(id)?.[0];
              if (dir !== undefined && module.renderedLength > 0) dirs.add(dir);
            }
          }
        },
      },
    ],
  });
  // Tailwind's base styles are in the built CSS, and Vite and Rolldown each
  // add a few lines that load the chunks
  const require = createRequire(`${UI}package.json`);
  const vite = dirname(require.resolve('vite/package.json'));
  const rolldown = dirname(createRequire(join(vite, 'package.json')).resolve('rolldown/package.json'));
  const tools = [dirname(require.resolve('tailwindcss/package.json')), vite, rolldown].map(npmPackage);
  const found = new Map([...[...dirs].map(npmPackage), ...tools].map((c) => [`${c.name} ${c.version}`, c]));
  return [
    ...found.values(),
    { name: 'shadcn/ui', version: '(src/components/ui)', licence: 'MIT', texts: [extra('shadcn-ui')] },
  ].map((c) => ({
    ...c,
    // Vite's file goes on to the tools it bundles, which stay on the build machine
    texts:
      c.name === 'vite'
        ? c.texts.map((t) => t.replace(/^[^]*?(?=^MIT License$)/m, '').replace(/^# Licenses of bundled dependencies[^]*/m, ''))
        : c.texts,
  }));
}

interface CargoPackage {
  readonly name: string;
  readonly version: string;
  readonly license: string | null;
  readonly source: string | null;
  readonly manifest_path: string;
}

/** The crates linked into one of the router's programs. */
function crates(workspace: string, program: string): Component[] {
  const cargo = (...args: string[]): string =>
    execFileSync('cargo', [...args, '--locked'], { cwd: workspace, encoding: 'utf8', maxBuffer: 1 << 28 });
  const { packages } = JSON.parse(cargo('metadata', '--format-version', '1')) as { packages: CargoPackage[] };
  const tree = cargo('tree', '-p', program, '-e', 'normal,no-proc-macro', '--target', ROUTER, '--prefix', 'none', '-f', '{p}');
  const linked = new Set([...tree.matchAll(/^(\S+) v(\S+)/gm)].map((m) => `${m[1] ?? ''} ${m[2] ?? ''}`));
  return packages
    .filter((p) => p.source !== null && linked.has(`${p.name} ${p.version}`))
    .map(({ name, version, license, manifest_path }) => {
      const licence = license ?? '';
      return { name, version, licence, texts: textsIn(dirname(manifest_path), name, licence) };
    });
}

const unescape = (html: string): string =>
  html
    .replaceAll('&lt;', '<')
    .replaceAll('&gt;', '>')
    .replaceAll('&quot;', '"')
    .replaceAll(/&#(\d+);/g, (_all, code: string) => String.fromCodePoint(Number(code)))
    .replaceAll(/&#x([\da-f]+);/gi, (_all, code: string) => String.fromCodePoint(Number.parseInt(code, 16)))
    .replaceAll('&amp;', '&');

// Rust's own crates, under its own notice
const RUSTS_OWN =
  /^(?:alloc|core|std|std-detect|sysroot|test|unwind|proc-macro|panic-(?:abort|unwind)|(?:compiler|profiler)-builtins|rustc-std-workspace-\w+)$/;

/**
 * What Rust links into a program for the router: from the notices its toolchain
 * comes with. A few crates aren't in those (1.100's have no addr2line, adler2,
 * miniz_oxide or object): `programs` or scripts/notices/ has them.
 */
function rustLibraries(programs: readonly Component[]): Component[] {
  const rustc = (...args: string[]): string => execFileSync('rustc', args, { cwd: RUST, encoding: 'utf8' }).trim();
  const root = rustc('--print', 'sysroot');
  const version = rustc('--version').split(' ')[1] ?? '';
  const licences = `${root}/share/doc/rust/licenses/`;
  const text = (name: string): string => readFileSync(`${licences}${name}.txt`, 'utf8');
  const body = (name: string, from: RegExp): string => text(name).slice(text(name).search(from));
  const linked = new Set(
    readdirSync(`${root}/lib/rustlib/${ROUTER}/lib`).flatMap(
      (f) => /^lib(.+)-[\da-f]+\.rlib$/.exec(f)?.[1]?.replaceAll('_', '-') ?? [],
    ),
  );
  const html = readFileSync(`${root}/share/doc/rust/COPYRIGHT-library.html`, 'utf8');
  const inside = new Map<string, Component>();
  for (const entry of html.split('<h3>').slice(1)) {
    const name = /^\S+ (.+)-\d+\.\d+\.\d+\S*<\/h3>/.exec(entry)?.[1]?.replaceAll('_', '-');
    if (name === undefined || !linked.has(name)) continue;
    const files = [...entry.matchAll(/<summary><code>([^<]+)<\/code><\/summary>\s*<pre>(.*?)<\/pre>/gs)].map((m) => ({
      file: m[1] ?? '',
      text: unescape(m[2] ?? ''),
    }));
    const mit = files.filter((f) => f.text.includes('Permission is hereby granted'));
    if (mit.length === 0) throw new Error(`${name}: no MIT text in Rust's notices`);
    const licence = unescape(/<b>License:<\/b> ([^<]*)</.exec(entry)?.[1] ?? '');
    inside.set(name, { name, version: `(in Rust ${version})`, licence, texts: mit.map((f) => f.text) });
  }
  if (inside.size === 0) throw new Error("none of the standard library's crates found in Rust's notices");
  for (const name of linked) {
    if (RUSTS_OWN.test(name) || inside.has(name)) continue;
    const same = programs.find((c) => c.name.replaceAll('_', '-') === name);
    inside.set(name, {
      name: same?.name ?? name,
      version: `(in Rust ${version})`,
      licence: same?.licence ?? 'MIT OR Apache-2.0',
      texts: same?.texts ?? [extra(name)],
    });
  }
  const mit = body('MIT', /Permission is hereby granted/);
  return [
    {
      name: 'Rust standard library',
      version,
      licence: 'MIT OR Apache-2.0, with parts under the licences below',
      texts: [
        `Copyright (c) The Rust Project Developers (see https://thanks.rust-lang.org)\nCopyright (c) 2014 Alex Crichton (backtrace)\nCopyright (c) 2019 The Crossbeam Project Developers (std::sync::mpmc)\n\n${mit}`,
        `Copyright (c) 1991-2024 Unicode, Inc. (Unicode tables)\n\n${text('Unicode-3.0')}`,
      ],
    },
    {
      name: 'LLVM libunwind and compiler-rt',
      version: `(in Rust ${version})`,
      licence: 'Apache-2.0 WITH LLVM-exception',
      texts: [
        `Copyright (c) 2003-2019 University of Illinois at Urbana-Champaign\n\n${text('LLVM-exception')}`,
        text('Apache-2.0'),
      ],
    },
    { name: 'musl', version: `(in Rust ${version})`, licence: 'MIT', texts: [extra('musl')] },
    ...[...inside.values()].sort(byName),
  ];
}

// where a licence's own words begin, after its title and copyright lines
const BODY =
  /^[ \t]*(?:Permission is hereby granted|Permission to use, copy|Redistribution and use in|This software is provided 'as-is')/m;
const TITLE = /^\W*(?:the )?(?:mit|isc|bsd|zlib)(?: \d-clause)?(?: licen[cs]e)?(?: \(mit\)| \(isc\))?\W*$/i;

/** A text as its copyright lines and the licence's words, which many packages share. */
function split(text: string): { notice: string; words: string } {
  const clean = text
    .replace(/^\uFEFF/, '')
    .replaceAll('\r\n', '\n')
    .replaceAll(/[ \t]+$/gm, '')
    .trim();
  const at = clean.search(BODY);
  if (at < 0) return { notice: '', words: clean };
  const lines = clean.slice(0, at).split('\n');
  return { notice: lines.filter((l) => l.trim() !== '' && !TITLE.test(l)).join('\n'), words: clean.slice(at) };
}

/** Every text once, with the packages under it and their own copyright lines. */
function texts(components: readonly Component[]): string {
  const groups = new Map<string, { words: string; notices: Map<string, string[]> }>();
  for (const c of components) {
    for (const text of c.texts) {
      const { notice, words } = split(text);
      const key = words.replaceAll(/[“”]/g, '"').replaceAll(/\s+/g, ' ');
      const group = groups.get(key) ?? { words, notices: new Map<string, string[]>() };
      groups.set(key, group);
      group.notices.set(notice, [...(group.notices.get(notice) ?? []), c.name]);
    }
  }
  return [...groups.values()]
    .map(({ words, notices }) => {
      const who = [...notices].map(([notice, names]) =>
        [[...new Set(names)].join(', '), ...notice.split('\n').filter((l) => l !== '')].join('\n    '),
      );
      return `${'='.repeat(78)}\n\n${who.join('\n\n')}\n\n${'-'.repeat(78)}\n\n${words}\n`;
    })
    .join('\n');
}

const list = (components: readonly Component[]): string =>
  components.map((c) => `  ${c.name} ${c.version}: ${c.licence}\n`).join('');

async function notices(): Promise<string> {
  const web = (await webPackages()).sort(byName);
  const programs = [...crates(RUST, 'milkflintd'), ...crates(`${RUST}dns/`, 'milkflint-dns')];
  const router = [...new Map(programs.map((c) => [`${c.name} ${c.version}`, c])).values()].sort(byName);
  const rust = rustLibraries(router);
  // the mark at the start says the text is UTF-8: the router's web server doesn't
  return `\uFEFFMilkFlint: third-party notices

MilkFlint's web interface, router services and DNS filter are under the MIT
License (LICENSE.txt). They are built with the software below, whose copyright
notices and licences follow. Where a licence offers a choice that includes MIT,
MilkFlint uses the software under MIT.

The image's other packages, OpenWrt's included, have licences of their own.

This file is made by "pnpm notices" (scripts/notices.ts).

In the web interface:

${list(web)}
In the router services and the DNS filter:

${list(router)}
Part of every Rust program:

${list(rust)}
${texts([...web, ...router, ...rust])}`;
}

const checking = process.argv.includes('--check');
if (checking && spawnSync('cargo', ['--version']).error !== undefined) {
  console.log('No cargo here: the third-party notices were not checked.');
  process.exit();
}
const now = await notices();
if (checking) {
  if (!existsSync(NOTICES) || readFileSync(NOTICES, 'utf8') !== now) {
    console.error('THIRD-PARTY-NOTICES.txt is out of date: run "pnpm notices" in ui/, and commit it.');
    process.exitCode = 1;
  }
} else {
  writeFileSync(NOTICES, now);
  console.log(`Wrote ${NOTICES} (${String(Math.round(now.length / 1024))} KB).`);
}
