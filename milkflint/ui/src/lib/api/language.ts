// The interface's language, the router's one setting, and LuCI's to match
// (rust/crates/milkflint-system/src/language.rs).
import { LocalizedError, msg } from '@/i18n/core';
import type { LanguageSetting } from '@/i18n/locales';
import { call } from '@/lib/ubus';
import type { MilkflintReply } from '@/lib/ubus-schema.generated';

/** LuCI's language now and the languages it has packs for (luci.languages). */
export type LuciLanguages = MilkflintReply<'milkflint.language', 'get'>['luci'];

export async function getLanguage(): Promise<{ language: LanguageSetting; luci: LuciLanguages }> {
  return call('milkflint.language', 'get', {});
}

/** Saves the setting; LuCI takes the first of `luci` it has a pack for. Returns what LuCI is set to. */
export async function saveLanguage(language: LanguageSetting, luci: readonly string[]): Promise<string> {
  const reply = await call('milkflint.language', 'set', { language, luci: [...luci] });
  if ('error' in reply) throw new LocalizedError(msg('language', 'error.notSaved', { error: reply.error }));
  return reply.luci;
}
