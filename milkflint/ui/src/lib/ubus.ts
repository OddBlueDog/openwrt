// Client for the router's JSON-RPC API (ubus over uhttpd's /ubus endpoint),
// the same API LuCI uses. Calls made in the same tick go out as one batched
// request. Every result is checked against a zod schema, so the rest of the
// app only ever sees data of the shape it expects.
import { z } from 'zod';
import {
  milkflintSchemas,
  type MilkflintArgs,
  type MilkflintMethod,
  type MilkflintObject,
  type MilkflintReply,
} from './ubus-schema.generated';

/** ubus status codes (libubus `enum ubus_msg_status`). */
export const UbusStatus = {
  ok: 0,
  invalidCommand: 1,
  invalidArgument: 2,
  methodNotFound: 3,
  notFound: 4,
  noData: 5,
  permissionDenied: 6,
  timeout: 7,
  notSupported: 8,
  unknownError: 9,
  connectionFailed: 10,
} as const;

const statusNames = new Map<number, string>(Object.entries(UbusStatus).map(([name, code]) => [code, name]));

export class UbusError extends Error {
  readonly code: number;
  /**
   * uhttpd's own JSON-RPC error (-32000 object not found, -32002 access
   * denied...) when the call never got an answer from the object: `code` is
   * then permissionDenied. Undefined when the object itself answered `code`.
   */
  readonly rpcError: number | undefined;

  constructor(object: string, method: string, code: number, rpcError?: number) {
    super(`${object}.${method}: ${statusNames.get(code) ?? `status ${code}`}`);
    this.name = 'UbusError';
    this.code = code;
    this.rpcError = rpcError;
  }
}

/** A reply that doesn't have the shape its schema expects: names the call, so a drifted schema says which. */
export class UbusReplyError extends Error {
  readonly object: string;
  readonly method: string;

  constructor(object: string, method: string, details: string) {
    super(`${object}.${method}: ${details}`);
    this.name = 'UbusReplyError';
    this.object = object;
    this.method = method;
  }
}

/** The session is unknown or expired: the user has to log in again. */
export class SessionExpiredError extends Error {
  constructor() {
    super('Session expired');
    this.name = 'SessionExpiredError';
  }
}

/** The router couldn't be reached at all (network down, rebooting, wrong address). */
export class UnreachableError extends Error {
  constructor(cause: unknown) {
    super('The router is not responding', { cause });
    this.name = 'UnreachableError';
  }
}

export const NULL_SESSION = '00000000000000000000000000000000';

let sessionId = NULL_SESSION;
const expiredListeners = new Set<() => void>();

export function setSessionId(id: string): void {
  sessionId = id;
}

export function getSessionId(): string {
  return sessionId;
}

/** A queued save or a later step of one must still belong to this login. */
export function requireSession(id: string): void {
  if (id !== sessionId) throw new SessionExpiredError();
}

/** Called when the router confirms that the current session is no longer valid. */
export function onSessionExpired(listener: () => void): () => void {
  expiredListeners.add(listener);
  return () => expiredListeners.delete(listener);
}

const rpcResponse = z.object({
  jsonrpc: z.literal('2.0'),
  id: z.number(),
  result: z.tuple([z.number()], z.unknown()).optional(),
  error: z.object({ code: z.number(), message: z.string() }).optional(),
});

interface Pending {
  id: number;
  object: string;
  method: string;
  params: unknown;
  session: string;
  resolve: (value: unknown) => void;
  reject: (reason: unknown) => void;
}

let nextId = 1;
let queue: Pending[] = [];

function flush(): void {
  const batch = queue;
  queue = [];
  void send(batch);
}

async function send(batch: Pending[], signal?: AbortSignal): Promise<void> {
  let body: unknown;
  try {
    const res = await fetch('/ubus', {
      method: 'POST',
      signal: signal ?? null,
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(
        batch.map((p) => ({
          jsonrpc: '2.0',
          id: p.id,
          method: 'call',
          params: [p.session, p.object, p.method, p.params],
        })),
      ),
    });
    body = await res.json();
  } catch (err) {
    for (const p of batch) p.reject(new UnreachableError(err));
    return;
  }

  const replies = new Map<number, z.infer<typeof rpcResponse>>();
  for (const item of Array.isArray(body) ? body : [body]) {
    const parsed = rpcResponse.safeParse(item);
    if (parsed.success) replies.set(parsed.data.id, parsed.data);
  }

  const denied: Pending[] = [];
  for (const p of batch) {
    const reply = replies.get(p.id);
    if (reply === undefined) {
      p.reject(new UbusError(p.object, p.method, UbusStatus.unknownError));
    } else if (reply.error !== undefined) {
      // -32002: access denied. For the signed-in session that's an expired
      // session, or a call its permissions (ACL) don't allow: checked below.
      // Another session's (a test bench member's) is its caller's to handle.
      if (reply.error.code === -32002 && p.session !== NULL_SESSION && p.session === sessionId) denied.push(p);
      else p.reject(new UbusError(p.object, p.method, UbusStatus.permissionDenied, reply.error.code));
    } else if (reply.result === undefined) {
      p.reject(new UbusError(p.object, p.method, UbusStatus.unknownError));
    } else {
      const [code, data] = reply.result;
      if (code === UbusStatus.ok) p.resolve(data ?? null);
      else p.reject(new UbusError(p.object, p.method, code));
    }
  }

  if (denied.length > 0) await settleDenied(denied, signal);
}

/**
 * Calls refused for a logged-in session: if the session still answers
 * session.access (allowed for every live session), they were missing from
 * its permissions. Only a matching denial of session.access confirms
 * expiry. A missing or malformed reply during a reload proves neither.
 */
async function settleDenied(denied: readonly Pending[], signal?: AbortSignal): Promise<void> {
  const first = denied[0];
  if (!first) return;
  const health = await checkSession(first.session, signal);
  for (const p of denied) {
    if (health === 'restarted') {
      p.reject(new SessionExpiredError());
    } else {
      if (health === 'up') {
        console.error(`ubus: ${p.object}.${p.method} isn't in this session's permissions (ACL)`);
      }
      p.reject(new UbusError(p.object, p.method, UbusStatus.permissionDenied));
    }
  }
  // A new sign-in can finish while the session.access check is in flight.
  if (health === 'restarted' && first.session === sessionId) for (const listener of expiredListeners) listener();
}

function checked<S extends z.ZodType>(object: string, method: string, schema: S, data: unknown): z.output<S> {
  const parsed = schema.safeParse(data);
  if (!parsed.success) throw new UbusReplyError(object, method, z.prettifyError(parsed.error));
  return parsed.data;
}

function enqueue(object: string, method: string, params: unknown, session: string, signal?: AbortSignal): Promise<unknown> {
  return new Promise((resolve, reject) => {
    const pending = { id: nextId++, object, method, params, session, resolve, reject };
    if (signal !== undefined) {
      // Its deadline mustn't cancel unrelated calls in the same tick.
      void send([pending], signal);
      return;
    }
    if (queue.length === 0) queueMicrotask(flush);
    queue.push(pending);
  });
}

const replySchemas = new Map<string, z.ZodType>(
  Object.entries(milkflintSchemas).flatMap(([obj, methods]) =>
    Object.entries(methods as Record<string, { reply: z.ZodType }>).map(([method, entry]) => [`${obj}.${method}`, entry.reply]),
  ),
);

/** Which session a call is made with: the signed-in one unless `session` is given (a test bench member's). */
export interface CallOptions {
  session?: string;
  /** A call with a deadline gets its own request. */
  signal?: AbortSignal;
}

/** Call a typed `milkflint.*` method with `params` and check the result against its generated schema. */
export function call<O extends MilkflintObject, M extends MilkflintMethod<O>>(
  object: O,
  method: M,
  params: MilkflintArgs<O, M>,
  options?: CallOptions,
): Promise<MilkflintReply<O, M>>;
/** Call `object.method` with `params` and check the result against `schema`. */
export function call<S extends z.ZodType>(
  object: string,
  method: string,
  params: Record<string, unknown>,
  schema: S,
  options?: CallOptions,
): Promise<z.output<S>>;
export async function call(
  object: string,
  method: string,
  params: unknown,
  schemaOrOptions?: z.ZodType | CallOptions,
  maybeOptions: CallOptions = {},
): Promise<unknown> {
  const hasExplicitSchema = schemaOrOptions instanceof z.ZodType;
  const options = hasExplicitSchema ? maybeOptions : (schemaOrOptions ?? {});
  const schema = hasExplicitSchema ? schemaOrOptions : replySchemas.get(`${object}.${method}`);
  if (schema === undefined) {
    throw new UbusReplyError(object, method, 'no generated schema for call');
  }
  const data = await enqueue(object, method, params, options.session ?? sessionId, options.signal);
  // rpcd passes an empty table on as no data at all: a milkflint method that
  // answered {} (every field of its reply left out, as Home's layout with
  // none saved) arrives as null, which its generated object schema refuses
  return checked(object, method, schema, hasExplicitSchema ? data : (data ?? {}));
}

/** Like `call`, for methods that return nothing useful. */
export async function exec(
  object: string,
  method: string,
  params: Record<string, unknown> = {},
  options: CallOptions = {},
): Promise<void> {
  await enqueue(object, method, params, options.session ?? sessionId, options.signal);
}

/** A call made without a session (only `session.login` is allowed that way). */
export async function callAnonymous<S extends z.ZodType>(
  object: string,
  method: string,
  params: Record<string, unknown>,
  schema: S,
): Promise<z.output<S>> {
  const data = await enqueue(object, method, params, NULL_SESSION);
  return checked(object, method, schema, data);
}

/**
 * Whether the router answers, and whether it still knows `session`: rpcd
 * keeps sessions in RAM, so one it no longer knows means it restarted.
 * 'down' also covers a router that answers but whose API isn't up yet.
 */
export async function routerHealth(session: string, timeoutMs: number): Promise<'up' | 'restarted' | 'down'> {
  return checkSession(session, AbortSignal.timeout(timeoutMs));
}

async function checkSession(session: string, signal?: AbortSignal): Promise<'up' | 'restarted' | 'down'> {
  try {
    const res = await fetch('/ubus', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ jsonrpc: '2.0', id: 0, method: 'call', params: [session, 'session', 'access', {}] }),
      cache: 'no-store',
      signal: signal ?? null,
    });
    const reply = rpcResponse.safeParse(await res.json()).data;
    if (!res.ok || reply?.id !== 0) return 'down';
    if (reply.result !== undefined) return reply.error === undefined && reply.result[0] === UbusStatus.ok ? 'up' : 'down';
    return reply.error?.code === -32002 ? 'restarted' : 'down';
  } catch {
    return 'down';
  }
}
