import { useEffect } from 'react';
import type { RestartPhase } from '../backup-reset/api';
import { useFollowUpgrade } from './queries';

/** The wait for the restart, one at a time. */
let waiting: AbortController | undefined;

/**
 * Waits for the router to restart and then reloads, while an upgrade is under
 * way, whoever started it. The wait outlives the page: the restarted router
 * knows no sessions, so signing in can take the page's place before the
 * reload. Only the router's word that the upgrade stopped ends it.
 */
export function useRestart(upgrade: 'under way' | 'stopped' | undefined, onPhase: (phase: RestartPhase) => void): void {
  const { mutate: follow } = useFollowUpgrade();
  useEffect(() => {
    if (upgrade === undefined) return;
    waiting?.abort();
    waiting = undefined;
    if (upgrade === 'stopped') return;
    let here = true;
    waiting = new AbortController();
    follow({ onPhase, signal: waiting.signal, here: () => here });
    return () => {
      here = false;
    };
  }, [upgrade, onPhase, follow]);
}
