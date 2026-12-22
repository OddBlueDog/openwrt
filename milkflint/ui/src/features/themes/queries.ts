// What Themes writes (see ARCHITECTURE.md). The themes themselves are the
// theme store's (lib/theme.ts, kept on the router); these are its writes as
// mutations, so a page shows each one's progress and failure the same way.
import { useMutation, type UseMutationResult } from '@tanstack/react-query';
import { addCustomTheme, deleteCustomTheme, saveCustomTheme, setThemeId } from '@/lib/theme';
import type { CustomTheme } from '@/theme/custom';
import type { ThemeDraft } from '@/theme/file';

/** Use a theme on every device. */
export function useUseTheme(): UseMutationResult<void, Error, string> {
  return useMutation({ mutationFn: setThemeId });
}

/** Take one of your themes off the router. */
export function useDeleteTheme(): UseMutationResult<void, Error, string> {
  return useMutation({ mutationFn: deleteCustomTheme });
}

/** Add a theme read from a file; it isn't put in use. */
export function useAddTheme(): UseMutationResult<CustomTheme, Error, ThemeDraft> {
  return useMutation({ mutationFn: addCustomTheme });
}

/** Save one of your themes, and with `use`, use it at once. */
export function useSaveTheme(): UseMutationResult<void, Error, { theme: CustomTheme; use: boolean }> {
  return useMutation({ mutationFn: ({ theme, use }: { theme: CustomTheme; use: boolean }) => saveCustomTheme(theme, { use }) });
}
