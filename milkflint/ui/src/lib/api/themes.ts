import { tx } from '@/i18n/core';
// The theme every device shows and the custom themes, kept on the router
// (source/feed/milkflint-ui/files/features/themes/rpcd.uc).
import { z } from 'zod';
import { LocalizedError, msg } from '@/i18n/core';
import { call } from '@/lib/ubus';
import { parseSettings, type ThemeSettings } from '@/theme/custom';

export async function getThemeSettings(): Promise<ThemeSettings> {
  return parseSettings(await call('milkflint.themes', 'get', {}, z.unknown()));
}

const saveReply = z.union([z.object({ saved: z.literal(true) }), z.object({ error: z.string() })]);

/** Replaces what the router keeps. */
export async function setThemeSettings(settings: ThemeSettings): Promise<void> {
  const reply = await call('milkflint.themes', 'set', { theme: settings.theme ?? '', custom: settings.custom }, saveReply);
  // 64 KB for them all, which many themes with every colour changed can reach
  if ('error' in reply && reply.error === 'size') throw new Error(tx('api', 'themes.yourThemesTogetherTakeMoreRoomThan'));
  if ('error' in reply) throw new LocalizedError(msg('api', 'themes.notSaved', { error: reply.error }));
}
