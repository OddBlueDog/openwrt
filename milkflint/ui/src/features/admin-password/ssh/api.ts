// SSH on Router access: Dropbear's settings (/etc/config/dropbear, through
// UCI) and the keys that may sign in as root, read and written as LuCI's
// SSH-Keys page does. Only dropbearkey's help is needed for curve support.
import { z } from 'zod';
import { readText, writeText } from '@/lib/api/files';
import { portsInUse } from '@/lib/api/ports';
import { getConfig, type Section } from '@/lib/api/uci';
import { call } from '@/lib/ubus';
import { type Curve, dropbearCurves, keysOf, type SshKey } from './keys';
import { serversOf } from './model';

export const AUTHORIZED_KEYS = '/etc/dropbear/authorized_keys';

export function getSshConfig(): Promise<Section[]> {
  return getConfig('dropbear');
}

export function readAuthorizedKeys(): Promise<string> {
  return readText(AUTHORIZED_KEYS);
}

/** dropbearkey is part of the same binary as the server. Help may go to
 * stderr with a non-zero exit status, even when the list is complete. */
async function readCurves(): Promise<Curve[] | undefined> {
  const help = await call(
    'file',
    'exec',
    { command: '/usr/bin/dropbearkey', params: ['-h'] },
    z.object({ stdout: z.string().optional(), stderr: z.string().optional() }),
  );
  return dropbearCurves(`${help.stdout ?? ''}\n${help.stderr ?? ''}`);
}

/** Dropbear's settings and the keys file's text, as the SSH and SSH keys tabs read them. */
export interface SshState {
  sections: Section[];
  keys: string;
  curves: Curve[] | undefined;
  parsedKeys: SshKey[];
  /** TCP ports something other than these SSH servers listens on (OpenVPN over TCP, say): not for an SSH server */
  portsTaken: number[];
}

export async function loadSsh(): Promise<SshState> {
  const [sections, keys, listening, curves] = await Promise.all([
    getSshConfig(),
    readAuthorizedKeys(),
    portsInUse('tcp').catch((): number[] => []),
    readCurves().catch(() => undefined),
  ]);
  const own = serversOf(sections)
    .filter((s) => s.enabled)
    .map((s) => Number(s.port));
  return { sections, keys, curves, parsedKeys: keysOf(keys, curves), portsTaken: listening.filter((p) => !own.includes(p)) };
}

/** Write the keys, if the file is still what the page read; root's alone (0600), as Dropbear wants. */
export function saveAuthorizedKeys(text: string, before: string): Promise<void> {
  return writeText(AUTHORIZED_KEYS, text, before, 0o600);
}
