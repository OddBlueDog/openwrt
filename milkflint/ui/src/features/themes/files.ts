import { tx } from '@/i18n/core';
// Themes as files, on the browser's side: one saved from here, and one read
// after its size has been checked. What's in them is src/theme/file.ts's.
import { errorMessage } from '@/lib/utils';
import type { CustomTheme } from '@/theme/custom';
import { exportName, exportTheme, MAX_FILE_BYTES, readThemeFile, type Result, type ThemeDraft, tooBig } from '@/theme/file';
import { themes as builtIn } from '@/theme/themes';

/** Hands one of your themes to the browser as a file. */
export function saveThemeFile(theme: CustomTheme): void {
  const url = URL.createObjectURL(new Blob([exportTheme(theme)], { type: 'application/json' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = exportName(theme);
  a.click();
  setTimeout(() => {
    URL.revokeObjectURL(url);
  }, 1000);
}

/** The theme in a file the user picked; a file too big for one isn't read at all. */
export async function openThemeFile(file: File): Promise<Result<ThemeDraft>> {
  if (file.size > MAX_FILE_BYTES) return { ok: false, error: tooBig() };
  try {
    return readThemeFile(await file.text(), builtIn);
  } catch (e) {
    return { ok: false, error: tx('themes', 'files.theBrowserCouldntReadIt', { value: errorMessage(e) }) };
  }
}
