// SSH keys that may sign in as root: /etc/dropbear/authorized_keys, one key
// a line as OpenSSH writes it ([options] type base64 [name]). Each key read
// from its base64 (type, curve or RSA size), with the fingerprint ssh-keygen -l
// prints, and how well it suits signing in here: a suggestion, never a
// reason to refuse it, so the keys people already have keep working. Edits
// change only the lines they add or remove: comments and lines this page
// doesn't know stay as they are (LuCI's page drops them).
import { sha256 } from '@/lib/sha256';

export type KeyKind = 'ed25519' | 'ed25519-sk' | 'rsa' | 'ecdsa' | 'ecdsa-sk' | 'dsa' | 'mldsa';

const CURVES = [256, 384, 521] as const;
export type Curve = (typeof CURVES)[number];

/** The ECDSA sizes compiled into the installed Dropbear, from dropbearkey -h.
 * Older builds may have just 256, or 256 and 384. A missing answer is unknown. */
export function dropbearCurves(help: string): Curve[] | undefined {
  const sizes = /^\s*ECDSA has sizes[ \t]+([0-9 \t]+)$/m.exec(help)?.[1]?.trim().split(/\s+/);
  return sizes === undefined ? undefined : CURVES.filter((n) => sizes.includes(String(n)));
}

interface KeyType {
  kind: KeyKind;
  curve?: Curve;
}

export interface SshKey extends KeyType {
  /** The line as the file has it, trimmed. */
  line: string;
  /** RSA modulus size. */
  bits: number | undefined;
  /** The name after the key, often user@computer. */
  comment: string;
  /** What comes before the key: from="…", command="…", restrictions Dropbear applies. */
  options: string | undefined;
  /** As ssh-keygen -l and ssh-add -l print it. */
  fingerprint: string;
  fit: Fit;
  note: string | undefined;
}

/** A preference for new keys is separate from support for existing logins. */
export type Fit = 'recommended' | 'works' | 'review' | 'weak' | 'unsupported' | 'unverified';

const TYPES: Readonly<Record<string, KeyType>> = {
  'ssh-ed25519': { kind: 'ed25519' },
  'sk-ssh-ed25519@openssh.com': { kind: 'ed25519-sk' },
  'ssh-rsa': { kind: 'rsa' },
  'ecdsa-sha2-nistp256': { kind: 'ecdsa', curve: 256 },
  'ecdsa-sha2-nistp384': { kind: 'ecdsa', curve: 384 },
  'ecdsa-sha2-nistp521': { kind: 'ecdsa', curve: 521 },
  'sk-ecdsa-sha2-nistp256@openssh.com': { kind: 'ecdsa-sk', curve: 256 },
  'ssh-dss': { kind: 'dsa' },
  // OpenSSH 10.6's post-quantum hybrid, and 10.4's experimental name for it
  'ssh-mldsa44-ed25519': { kind: 'mldsa' },
  'ssh-mldsa44-ed25519@openssh.com': { kind: 'mldsa' },
};

export function keyLabel({ kind, curve }: KeyType): string {
  switch (kind) {
    case 'ed25519':
      return 'Ed25519';
    case 'ed25519-sk':
      return 'Ed25519 on a security key';
    case 'rsa':
      return 'RSA';
    case 'ecdsa':
      return `ECDSA P-${String(curve)}`;
    case 'ecdsa-sk':
      return 'ECDSA P-256 on a security key';
    case 'dsa':
      return 'DSA';
    case 'mldsa':
      return 'ML-DSA + Ed25519 (post-quantum)';
  }
}

export function preferredCurves(curves: readonly Curve[] | undefined): (384 | 521)[] {
  return (curves ?? []).filter((c) => c !== 256);
}

function fitOf(key: KeyType, bits: number | undefined, curves: readonly Curve[] | undefined): Pick<SshKey, 'fit' | 'note'> {
  const { kind, curve } = key;
  if (curve !== undefined) {
    if (curves === undefined)
      return { fit: 'unverified', note: `Couldn’t check whether this router accepts P-${curve}. Keep another way to sign in.` };
    if (!curves.includes(curve))
      return { fit: 'unsupported', note: `This build of Dropbear can’t use P-${curve} for sign-in. You can still save the key.` };
    if (curve !== 256) return { fit: 'recommended', note: undefined };
  }
  if (kind === 'dsa')
    return { fit: 'unsupported', note: 'Dropbear no longer accepts DSA keys. Add a new key before removing this one.' };
  if (kind === 'mldsa')
    return { fit: 'unsupported', note: 'This post-quantum key can be saved, but Dropbear can’t use it for sign-in yet.' };
  if (kind === 'rsa') {
    if (bits !== undefined && bits < 1024)
      return { fit: 'unsupported', note: `This ${bits}-bit RSA key is too short for Dropbear. Add and test a new key.` };
    if (bits !== undefined && bits < 2048)
      return { fit: 'weak', note: `This ${bits}-bit RSA key is below the 2048-bit minimum we recommend. Replace it soon.` };
    return { fit: 'works', note: undefined };
  }
  if (kind === 'ecdsa-sk' || kind === 'ed25519-sk')
    return {
      fit: 'review',
      note: 'Dropbear supports Ed25519 and P-256 on security keys. Switching to a software key would give up hardware protection.',
    };
  const choices = preferredCurves(curves)
    .map((c) => `P-${c}`)
    .join(' or ');
  return {
    fit: 'review',
    note:
      choices === ''
        ? `${keyLabel(key)} still works. Consider updating the firmware for a wider choice of curves.`
        : `${keyLabel(key)} still works. For a larger security margin, choose ECDSA ${choices} for new keys.`,
  };
}

function decodeBase64(s: string): Uint8Array | undefined {
  if (!/^[A-Za-z0-9+/]+={0,2}$/.test(s)) return undefined;
  try {
    return Uint8Array.from(atob(s), (c) => c.charCodeAt(0));
  } catch {
    return undefined;
  }
}

/** The length-prefixed fields of a key in SSH's wire format; undefined when they don't add up. */
function wireFields(blob: Uint8Array): Uint8Array[] | undefined {
  const view = new DataView(blob.buffer, blob.byteOffset, blob.byteLength);
  const out: Uint8Array[] = [];
  for (let at = 0; at < blob.length;) {
    if (at + 4 > blob.length) return undefined;
    const n = view.getUint32(at);
    at += 4;
    if (at + n > blob.length) return undefined;
    out.push(blob.subarray(at, at + n));
    at += n;
  }
  return out;
}

/** A big number's size in bits (an mpint: big-endian, maybe a leading zero byte). */
function bitLength(mpint: Uint8Array): number {
  const start = mpint.findIndex((b) => b !== 0);
  if (start === -1) return 0;
  return (mpint.length - start - 1) * 8 + Math.floor(Math.log2(mpint[start] ?? 1)) + 1;
}

function fingerprint(blob: Uint8Array): string {
  return `SHA256:${btoa(String.fromCharCode(...sha256(blob))).replace(/=+$/, '')}`;
}

/** Where the options before a key end: the first space outside quotes. */
function optionsEnd(line: string): number {
  let quoted = false;
  for (let i = 0; i < line.length; i++) {
    const c = line[i];
    if (quoted && c === '\\') i++;
    else if (c === '"') quoted = !quoted;
    else if (!quoted && (c === ' ' || c === '\t')) return i;
  }
  return line.length;
}

/** One line of authorized_keys; undefined for a comment, a blank or anything that isn't a key. */
export function parseKey(raw: string, curves?: readonly Curve[]): SshKey | undefined {
  const line = raw.trim();
  if (line === '' || line.startsWith('#')) return undefined;
  const first = line.split(/\s+/, 1)[0] ?? '';
  const end = Object.hasOwn(TYPES, first) ? 0 : optionsEnd(line);
  const options = end === 0 ? undefined : line.slice(0, end);
  const [type = '', base64 = '', ...name] = line.slice(end).trim().split(/\s+/);
  const key = TYPES[type];
  if (key === undefined || !Object.hasOwn(TYPES, type)) return undefined;
  const blob = decodeBase64(base64);
  const fields = blob === undefined ? undefined : wireFields(blob);
  if (blob === undefined || fields === undefined) return undefined;
  const decoder = new TextDecoder();
  if (decoder.decode(fields[0]) !== type) return undefined;
  // An algorithm name alone doesn't establish the curve or even that a public
  // key follows. Check the SSH fields before counting this as a way in.
  const { kind, curve } = key;
  const sk = kind === 'ecdsa-sk' || kind === 'ed25519-sk';
  if (sk && (fields.at(-1)?.length ?? 0) === 0) return undefined;
  if (curve !== undefined) {
    const point = fields[2];
    if (
      fields.length !== (sk ? 4 : 3) ||
      decoder.decode(fields[1]) !== `nistp${curve}` ||
      point?.[0] !== 4 ||
      point.length !== 1 + 2 * Math.ceil(curve / 8)
    )
      return undefined;
  }
  if (kind === 'ed25519' || kind === 'ed25519-sk') {
    if (fields.length !== (sk ? 3 : 2) || fields[1]?.length !== 32) return undefined;
  }
  let bits: number | undefined;
  if (kind === 'rsa') {
    // ssh-rsa: e, then n
    if (fields.length !== 3 || fields[1] === undefined || fields[2] === undefined || bitLength(fields[1]) < 2) return undefined;
    bits = bitLength(fields[2]);
    if (bits === 0) return undefined;
  }
  return {
    line,
    ...key,
    bits,
    comment: name.join(' '),
    options,
    fingerprint: fingerprint(blob),
    ...fitOf(key, bits, curves),
  };
}

const lines = (text: string): string[] => text.split(/\r?\n/);

/** The keys in the file, in its order. */
export function keysOf(text: string, curves?: readonly Curve[]): SshKey[] {
  return lines(text).flatMap((l) => parseKey(l, curves) ?? []);
}

/** The file without that key's line; every other line as it was. */
export function removeKey(text: string, line: string): string {
  return lines(text)
    .filter((l) => l.trim() !== line)
    .join('\n');
}

export type AddResult =
  | { text: string; added: number; notes: string[]; preview: SshKey[]; error?: undefined }
  | { error: string; text?: undefined; added?: undefined; notes?: undefined; preview?: undefined };

/**
 * The file with the keys pasted (one a line) added at its end: any public
 * key, with advice for the ones worth reviewing. Refuse all of
 * them, only for what isn't a public key or is one already there.
 */
export function addKeys(text: string, input: string, curves?: readonly Curve[]): AddResult {
  if (input.includes('PRIVATE KEY-----'))
    return { error: 'That’s a private key. Keep it on your computer. Paste only the public key from the .pub file.' };
  const known = new Map(keysOf(text, curves).map((k) => [k.fingerprint, k]));
  const added: SshKey[] = [];
  for (const raw of lines(input)) {
    const l = raw.trim();
    if (l === '' || l.startsWith('#')) continue;
    const key = parseKey(l, curves);
    if (key === undefined)
      return {
        error:
          'That isn’t an SSH public key. Paste the complete line from the .pub file, including the key type and the encoded key.',
      };
    const same = known.get(key.fingerprint);
    if (same !== undefined) return { error: `That key is already added${same.comment === '' ? '' : ` (as “${same.comment}”)`}.` };
    known.set(key.fingerprint, key);
    added.push(key);
  }
  const notes = [...new Set(added.flatMap((k) => (k.note === undefined ? [] : [k.note])))];
  if (added.length === 0) return { text, added: 0, notes, preview: [] };
  const base = text === '' || text.endsWith('\n') ? text : `${text}\n`;
  return { text: `${base}${added.map((k) => k.line).join('\n')}\n`, added: added.length, notes, preview: added };
}

/** Only count keys with a supported type when checking for lockout. */
export const signsIn = (k: SshKey): boolean => k.fit !== 'unsupported' && k.fit !== 'unverified';
