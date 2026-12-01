// Unit tests for JSON Schema -> Zod v4 generation and typed ubus.call() dispatch.
import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';
import { z } from 'zod';
import { generateUbusSchemaSource, type Manifest } from '../scripts/generate-ubus-schema.ts';
import { call, UbusReplyError } from '../src/lib/ubus.ts';

const request = z.object({ id: z.number() });
const realFetch = globalThis.fetch;

afterEach(() => {
  globalThis.fetch = realFetch;
});

function mockUbus(reply: unknown): void {
  globalThis.fetch = (_input, init) => {
    const body: unknown = JSON.parse(typeof init?.body === 'string' ? init.body : 'null');
    const replies = (Array.isArray(body) ? body : [body]).map((item) => ({
      jsonrpc: '2.0',
      id: request.parse(item).id,
      result: [0, reply],
    }));
    return Promise.resolve(Response.json(replies));
  };
}

test('generateUbusSchemaSource emits Zod v4 schemas for Draft 2020-12 constructs', () => {
  const manifest: Manifest = {
    version: 1,
    objects: [
      {
        feature: 'sample',
        object: 'milkflint.sample',
        methods: [
          {
            name: 'op',
            policy: [
              { name: 'mode', type: 'string' },
              { name: 'count', type: 'int32' },
              { name: 'tags', type: 'array' },
            ],
            args_typed: true,
            reply_typed: true,
            args: {
              type: 'object',
              properties: {
                mode: { $ref: '#/$defs/Mode', description: 'The mode */ active' },
                count: { type: ['integer', 'null'] },
                tags: { type: 'array', items: { type: 'string' } },
              },
              required: ['mode'],
              $defs: {
                Mode: {
                  oneOf: [
                    { type: 'string', const: 'fast' },
                    { type: 'string', const: 'safe' },
                  ],
                },
              },
            },
            reply: {
              anyOf: [
                {
                  type: 'object',
                  properties: {
                    ok: { type: 'boolean' },
                    pair: { prefixItems: [{ type: 'string' }, { type: 'number' }] },
                    labels: { type: 'object', additionalProperties: { type: 'string' } },
                  },
                  required: ['ok', 'pair', 'labels'],
                },
                {
                  type: 'object',
                  properties: { error: { type: 'string' } },
                  required: ['error'],
                },
              ],
            },
          },
          {
            name: 'untyped',
            policy: [],
            args_typed: true,
            reply_typed: false,
            args: { type: 'object', properties: {}, additionalProperties: false },
            reply: true,
          },
        ],
      },
    ],
  };

  const src = generateUbusSchemaSource(manifest);
  assert.ok(src.includes('typed: 1, total: 2'), src);
  assert.ok(src.includes('z.enum(["fast", "safe"])'), src);
  assert.ok(src.includes('The mode * / active'), src);
  assert.ok(src.includes('count: z.number().nullable().optional()'), src);
  assert.ok(src.includes('tags: z.array(z.string()).optional()'), src);
  assert.ok(src.includes('pair: z.tuple([z.string(), z.number()])'), src);
  assert.ok(src.includes('labels: z.record(z.string(), z.string())'), src);
  assert.ok(!src.includes('untyped'), src);
});

test('typed call validates milkflint.dns.status and milkflint.mesh.sync replies', async () => {
  mockUbus({
    installed: true,
    running: true,
    outside: { how: 'front', program: 'AdGuardHome', addr: '127.0.0.1', port: 53, file: null },
  });
  const dns = await call('milkflint.dns', 'status', {});
  assert.equal(dns.installed, true);
  assert.ok(dns.outside !== undefined && dns.outside !== null);
  assert.equal(dns.outside.how, 'front');
  assert.equal(dns.outside.program, 'AdGuardHome');

  mockUbus({ synced: true, enabled: false });
  const mesh = await call('milkflint.mesh', 'sync', {});
  assert.equal(mesh.synced, true);
  assert.equal(mesh.enabled, false);
});

test('typed call rejects malformed reply with UbusReplyError', async () => {
  mockUbus({ synced: 'yes', enabled: false });
  await assert.rejects(call('milkflint.mesh', 'sync', {}), (err: unknown) => {
    assert.ok(err instanceof UbusReplyError);
    assert.equal(err.object, 'milkflint.mesh');
    assert.equal(err.method, 'sync');
    return true;
  });
});
