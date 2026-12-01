// Generates ui/src/lib/ubus-schema.generated.ts from `milkflintd dev-schema`.
// Run via `pnpm schema:generate` (or `pnpm schema:check` in CI).
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import * as prettier from 'prettier';

export interface PolicyEntry {
  name: string;
  type: string;
}

export type JsonSchema = boolean | JsonSchemaObject;

export interface JsonSchemaObject {
  $ref?: string;
  $defs?: Record<string, JsonSchema>;
  type?: string | string[];
  const?: unknown;
  enum?: unknown[];
  anyOf?: JsonSchema[];
  oneOf?: JsonSchema[];
  allOf?: JsonSchema[];
  items?: JsonSchema;
  prefixItems?: JsonSchema[];
  properties?: Record<string, JsonSchema>;
  required?: string[];
  additionalProperties?: JsonSchema;
  description?: string;
}

export interface MethodManifest {
  name: string;
  policy: PolicyEntry[];
  args_typed: boolean;
  reply_typed: boolean;
  args: JsonSchema;
  reply: JsonSchema;
}

export interface ObjectManifest {
  feature: string;
  object: string;
  methods: MethodManifest[];
}

export interface Manifest {
  version: number;
  objects: ObjectManifest[];
}

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function isNullSchema(schema: JsonSchema, defs: Record<string, JsonSchema>, seen: Set<string>): boolean {
  if (typeof schema === 'boolean') return false;
  if (schema.$ref !== undefined) {
    const resolved = resolveRef(schema.$ref, defs, seen);
    return resolved !== undefined && isNullSchema(resolved, defs, seen);
  }
  return schema.type === 'null' || schema.const === null;
}

function resolveRef(ref: string, defs: Record<string, JsonSchema>, seen: Set<string>): JsonSchema | undefined {
  const prefix = '#/$defs/';
  if (!ref.startsWith(prefix)) return undefined;
  const name = ref.slice(prefix.length);
  if (seen.has(name)) return undefined;
  const target = defs[name];
  if (target === undefined) return undefined;
  seen.add(name);
  return target;
}

function literalExpr(value: unknown): string {
  if (value === null) return 'z.null()';
  if (typeof value === 'string') return `z.literal(${JSON.stringify(value)})`;
  if (typeof value === 'number' || typeof value === 'boolean') return `z.literal(${String(value)})`;
  return 'z.unknown()';
}

function sanitizeComment(text: string): string {
  return text.replaceAll('*/', '* /').replace(/\s+/g, ' ').trim();
}

function formatKey(key: string): string {
  return /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(key) ? key : JSON.stringify(key);
}

function extractConstString(schema: JsonSchema, defs: Record<string, JsonSchema>): string | undefined {
  if (typeof schema === 'boolean') return undefined;
  if (schema.$ref !== undefined) {
    const target = resolveRef(schema.$ref, defs, new Set());
    return target === undefined ? undefined : extractConstString(target, defs);
  }
  if (typeof schema.const === 'string') return schema.const;
  if (Array.isArray(schema.enum) && schema.enum.length === 1 && typeof schema.enum[0] === 'string') {
    return schema.enum[0];
  }
  return undefined;
}

function schemaToZod(schema: JsonSchema, defs: Record<string, JsonSchema>, seen: Set<string>): string {
  if (typeof schema === 'boolean') {
    return schema ? 'z.unknown()' : 'z.never()';
  }

  if (schema.$ref !== undefined) {
    const nextSeen = new Set(seen);
    const resolved = resolveRef(schema.$ref, defs, nextSeen);
    return resolved === undefined ? 'z.unknown()' : schemaToZod(resolved, defs, nextSeen);
  }

  if (schema.const !== undefined) {
    return literalExpr(schema.const);
  }

  if (Array.isArray(schema.enum) && schema.enum.length > 0) {
    if (schema.enum.every((v): v is string => typeof v === 'string')) {
      return `z.enum([${schema.enum.map((s) => JSON.stringify(s)).join(', ')}])`;
    }
    return `z.union([${schema.enum.map((v) => literalExpr(v)).join(', ')}])`;
  }

  const variants = schema.anyOf ?? schema.oneOf;
  if (Array.isArray(variants) && variants.length > 0) {
    const hasNull = variants.some((v) => isNullSchema(v, defs, new Set(seen)));
    const nonNull = variants.filter((v) => !isNullSchema(v, defs, new Set(seen)));
    if (nonNull.length === 0) return 'z.null()';
    const constStrings = nonNull.map((v) => extractConstString(v, defs));
    if (constStrings.every((s): s is string => s !== undefined)) {
      const base =
        constStrings.length === 1
          ? `z.literal(${JSON.stringify(constStrings[0])})`
          : `z.enum([${constStrings.map((s) => JSON.stringify(s)).join(', ')}])`;
      return hasNull ? `${base}.nullable()` : base;
    }
    if (nonNull.length === 1 && nonNull[0] !== undefined) {
      const inner = schemaToZod(nonNull[0], defs, seen);
      return hasNull ? `${inner}.nullable()` : inner;
    }
    const union = `z.union([${nonNull.map((v) => schemaToZod(v, defs, seen)).join(', ')}])`;
    return hasNull ? `${union}.nullable()` : union;
  }

  if (Array.isArray(schema.allOf) && schema.allOf.length > 0) {
    if (schema.allOf.length === 1 && schema.allOf[0] !== undefined) {
      return schemaToZod(schema.allOf[0], defs, seen);
    }
    return schema.allOf.map((s) => schemaToZod(s, defs, seen)).reduce((acc, next) => `${acc}.and(${next})`);
  }

  if (Array.isArray(schema.type)) {
    const hasNull = schema.type.includes('null');
    const nonNullTypes = schema.type.filter((t) => t !== 'null');
    if (nonNullTypes.length === 0) return 'z.null()';
    if (nonNullTypes.length === 1 && nonNullTypes[0] !== undefined) {
      const single = schemaToZod({ ...schema, type: nonNullTypes[0] }, defs, seen);
      return hasNull ? `${single}.nullable()` : single;
    }
    const union = `z.union([${nonNullTypes.map((t) => schemaToZod({ ...schema, type: t }, defs, seen)).join(', ')}])`;
    return hasNull ? `${union}.nullable()` : union;
  }

  const effectiveType =
    schema.type ??
    (Array.isArray(schema.prefixItems) || schema.items !== undefined
      ? 'array'
      : isObject(schema.properties) ||
          (schema.additionalProperties !== undefined && typeof schema.additionalProperties !== 'boolean')
        ? 'object'
        : undefined);

  switch (effectiveType) {
    case 'string':
      return 'z.string()';
    case 'boolean':
      return 'z.boolean()';
    case 'integer':
    case 'number':
      return 'z.number()';
    case 'null':
      return 'z.null()';
    case 'array': {
      if (Array.isArray(schema.prefixItems) && schema.prefixItems.length > 0) {
        return `z.tuple([${schema.prefixItems.map((i) => schemaToZod(i, defs, seen)).join(', ')}])`;
      }
      if (schema.items !== undefined) {
        return `z.array(${schemaToZod(schema.items, defs, seen)})`;
      }
      return 'z.array(z.unknown())';
    }
    case 'object': {
      if (isObject(schema.properties)) {
        const required = new Set(schema.required ?? []);
        const entries = Object.entries(schema.properties).map(([key, prop]) => {
          const expr = schemaToZod(prop, defs, seen);
          const withOpt = required.has(key) ? expr : `${expr}.optional()`;
          const desc =
            !isObject(prop) || typeof prop['description'] !== 'string' ? undefined : sanitizeComment(prop['description']);
          const doc = desc !== undefined && desc.length > 0 ? `/** ${desc} */\n` : '';
          return `${doc}${formatKey(key)}: ${withOpt}`;
        });
        return entries.length === 0 ? 'z.object({})' : `z.object({\n${entries.join(',\n')},\n})`;
      }
      if (schema.additionalProperties !== undefined && typeof schema.additionalProperties !== 'boolean') {
        return `z.record(z.string(), ${schemaToZod(schema.additionalProperties, defs, seen)})`;
      }
      return 'z.record(z.string(), z.unknown())';
    }
    case undefined:
      return 'z.unknown()';
    default:
      return 'z.unknown()';
  }
}

function rootToZod(schema: JsonSchema): string {
  const defs = isObject(schema) && isObject(schema['$defs']) ? (schema['$defs'] as Record<string, JsonSchema>) : {};
  return schemaToZod(schema, defs, new Set());
}

/** Converts a Rust `milkflintd dev-schema` manifest into TypeScript source exporting Zod v4 schemas. */
export function generateUbusSchemaSource(manifest: Manifest): string {
  let totalMethods = 0;
  let typedMethods = 0;
  const objectEntries: string[] = [];

  for (const obj of manifest.objects) {
    totalMethods += obj.methods.length;
    const typed = obj.methods.filter((m) => m.reply_typed);
    typedMethods += typed.length;
    if (typed.length === 0) continue;

    const methodEntries = typed.map((m) => {
      const argsZod = m.args_typed ? rootToZod(m.args) : 'z.record(z.string(), z.unknown())';
      const replyZod = rootToZod(m.reply);
      return `${formatKey(m.name)}: { args: ${argsZod}, reply: ${replyZod} }`;
    });

    objectEntries.push(`${formatKey(obj.object)}: {\n${methodEntries.join(',\n')}\n}`);
  }

  return [
    '// Generated by `pnpm schema:generate` from `milkflintd dev-schema`.',
    '// Do not edit by hand; update the Rust wire structs and re-run `pnpm schema:generate`.',
    "import { z } from 'zod';",
    '',
    `export const milkflintSchemaCoverage = { typed: ${String(typedMethods)}, total: ${String(totalMethods)} } as const;`,
    '',
    `export const milkflintSchemas = {\n${objectEntries.join(',\n')}\n} as const;`,
    '',
    'export type MilkflintObject = keyof typeof milkflintSchemas;',
    'export type MilkflintMethod<O extends MilkflintObject> = keyof (typeof milkflintSchemas)[O] & string;',
    'export type MilkflintArgs<O extends MilkflintObject, M extends MilkflintMethod<O>> = (typeof milkflintSchemas)[O][M] extends { args: infer A extends z.ZodType } ? z.input<A> : never;',
    'export type MilkflintReply<O extends MilkflintObject, M extends MilkflintMethod<O>> = (typeof milkflintSchemas)[O][M] extends { reply: infer R extends z.ZodType } ? z.output<R> : never;',
    '',
  ].join('\n');
}

function readManifestFromCargo(rustManifestPath: string): Manifest {
  const stdout = execFileSync(
    'cargo',
    ['run', '--quiet', '--manifest-path', rustManifestPath, '-p', 'milkflintd', '--features', 'schema', '--', 'dev-schema'],
    { encoding: 'utf8', maxBuffer: 16 * 1024 * 1024 },
  );
  return JSON.parse(stdout) as Manifest;
}

async function formatSource(source: string, targetPath: string): Promise<string> {
  const config = await prettier.resolveConfig(targetPath);
  return prettier.format(source, { ...config, filepath: targetPath });
}

async function main(): Promise<void> {
  const args = process.argv.slice(2);
  const checkMode = args.includes('--check');
  const inputIdx = args.indexOf('--input');
  const inputPath = inputIdx >= 0 ? args[inputIdx + 1] : undefined;

  const scriptsDir = dirname(fileURLToPath(import.meta.url));
  const uiDir = resolve(scriptsDir, '..');
  const rustManifestPath = resolve(uiDir, '..', 'rust', 'Cargo.toml');
  const outputPath = resolve(uiDir, 'src', 'lib', 'ubus-schema.generated.ts');

  const manifest =
    inputPath !== undefined ? (JSON.parse(readFileSync(inputPath, 'utf8')) as Manifest) : readManifestFromCargo(rustManifestPath);

  const formatted = await formatSource(generateUbusSchemaSource(manifest), outputPath);

  if (checkMode) {
    let existing: string;
    try {
      existing = readFileSync(outputPath, 'utf8');
    } catch {
      existing = '';
    }
    if (existing !== formatted) {
      console.error('ubus-schema.generated.ts is out of date. Run `pnpm schema:generate` from ui/.');
      process.exitCode = 1;
    } else {
      console.log('ubus-schema.generated.ts is up to date.');
    }
    return;
  }

  writeFileSync(outputPath, formatted, 'utf8');
  console.log(`Generated ${outputPath}`);
}

const isCli = process.argv[1] !== undefined && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isCli) {
  await main();
}
