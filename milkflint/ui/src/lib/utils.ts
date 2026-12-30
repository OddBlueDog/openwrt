import { clsx, type ClassValue } from 'clsx';
import { twMerge } from 'tailwind-merge';
import { LocalizedError, show, tx } from '@/i18n/core';
import { SessionExpiredError, UnreachableError } from '@/lib/ubus';

export function cn(...inputs: ClassValue[]): string {
  return twMerge(clsx(inputs));
}

/**
 * The message of an unknown thrown value, for showing to the user: in the
 * language shown for the errors the interface makes (LocalizedError, the
 * router not answering, a session that ended); as it came for anything else.
 */
export function errorMessage(err: unknown): string {
  if (err instanceof LocalizedError) return show(err.text);
  if (err instanceof UnreachableError) return tx('common', 'error.unreachable');
  if (err instanceof SessionExpiredError) return tx('common', 'error.sessionExpired');
  return err instanceof Error ? err.message : String(err);
}
