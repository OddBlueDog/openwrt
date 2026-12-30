import { tx } from '@/i18n/core';
// USB storage's router side: the drives, the services and the account as
// milkflint.storage reports them, its actions (Safely remove, the sharing
// password, the media server's rescan), and the settings it edits
// (milkflint.storage, samba4's shares, minidlna's folders).
import { z } from 'zod';
import { getConfig, type Section } from '@/lib/api/uci';
import { call } from '@/lib/ubus';
import { type Addresses, type Drive, settingsOf, type StorageConfig, type StorageSettings } from './model';

const driveSchema = z.object({
  device: z.string(),
  disk: z.string(),
  name: z.string(),
  label: z.string().nullable(),
  vendor: z.string(),
  model: z.string(),
  size: z.number(),
  used: z.number().nullable(),
  free: z.number().nullable(),
  fs: z.string().nullable(),
  mount: z.string().nullable(),
  readonly: z.boolean(),
  reason: z.enum(['windows', 'unknown', 'errors']).nullable(),
});

const serviceSchema = z.object({ on: z.boolean(), running: z.boolean() });

const statusSchema = z.object({
  drives: z.array(driveSchema),
  sharing: serviceSchema,
  media: serviceSchema,
  account: z.object({ name: z.string(), password_set: z.boolean() }),
  addresses: z.object({ ipv4: z.string().nullable(), hostname: z.string() }),
});

export interface StorageStatus {
  drives: Drive[];
  sharing: { on: boolean; running: boolean };
  media: { on: boolean; running: boolean };
  account: { name: string; password_set: boolean };
  addresses: Addresses;
}

export function getStatus(): Promise<StorageStatus> {
  return call('milkflint.storage', 'status', {}, statusSchema);
}

export interface StorageData {
  config: StorageConfig;
  settings: StorageSettings;
}

/** The saved settings; null when the firmware has neither Samba nor minidlna. */
export async function loadStorage(): Promise<StorageData | null> {
  const none = (): Section[] => [];
  const [milkflint, samba4, minidlna] = await Promise.all([
    getConfig('milkflint').catch(none),
    getConfig('samba4').catch(none),
    getConfig('minidlna').catch(none),
  ]);
  if (samba4.length === 0 && minidlna.length === 0) return null;
  const config = { milkflint, samba4, minidlna };
  return { config, settings: settingsOf(config) };
}

const doneSchema = z.object({ ok: z.boolean(), error: z.string().optional() });

/** An action's reply: done, or why not (said in words the page shows). */
async function done(reply: Promise<z.output<typeof doneSchema>>): Promise<void> {
  const r = await reply;
  if (!r.ok) throw new Error(r.error ?? tx('storage', 'api.itDidntWork'));
}

const foldersSchema = z.object({ path: z.string(), folders: z.array(z.string()) });

/** The folders in a folder on a mounted drive, by name, for the folder picker. */
export async function getFolders(path: string): Promise<string[]> {
  return (await call('milkflint.storage', 'folders', { path }, foldersSchema)).folders;
}

/** The sharing account's password (and its name, made the account if it's new). */
export function setSharePassword({ password, account }: { password: string; account: string }): Promise<void> {
  return done(call('milkflint.storage', 'password', { password, account }, doneSchema));
}

/** Unmounts every part of the drive and powers it down. */
export function ejectDrive(disk: string): Promise<void> {
  return done(call('milkflint.storage', 'eject', { device: disk }, doneSchema));
}

/** The media server reads every folder again. */
export function rescanMedia(): Promise<void> {
  return done(call('milkflint.storage', 'rescan', {}, doneSchema));
}
