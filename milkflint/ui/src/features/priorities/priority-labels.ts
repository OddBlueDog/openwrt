// Settings and saved reports carry stable values. Translate them only for display.
import { tx } from '@/i18n/core';
import type { Service } from './priority-presets';
import type { WifiQueue } from './priority-match';
import type { Restoration } from './priority-diagnostics';
import type { Watch } from './priority-watch';

export function priorityLabel(priority: Service['priority']): string {
  switch (priority) {
    case 'gaming':
      return tx('priorities', 'priorityTrust.gaming');
    case 'voice':
      return tx('priorities', 'priorityMatch.voice');
    case 'video':
      return tx('priorities', 'priorityMatch.video');
    case 'normal':
      return tx('priorities', 'priorityMatch.normal');
    case 'background':
      return tx('priorities', 'priorityMatch.background');
  }
}

export function queueName(queue: WifiQueue | 'Bulk'): string {
  switch (queue) {
    case 'Best effort':
      return tx('priorities', 'priorityMatch.bestEffort');
    case 'Bulk':
      return tx('priorities', 'priorityMatch.bulk');
    case 'Voice':
      return tx('priorities', 'priorityMatch.voice');
    case 'Video':
      return tx('priorities', 'priorityMatch.video');
    case 'Custom map':
      return tx('priorities', 'priorityMatch.customMap');
    case 'Background':
      return tx('priorities', 'priorityMatch.background');
  }
}

export function restorationLabel(reply: Restoration): string {
  switch (reply) {
    case 'Configured':
      return tx('priorities', 'priorityDiagnostics.configured');
    case 'Enabled in kernel':
      return tx('priorities', 'priorityDiagnostics.enabledInKernel');
    case 'Unknown':
      return tx('priorities', 'priorityCompare.unknown');
    case 'Disabled':
      return tx('priorities', 'priorityDiagnostics.disabled');
    case 'Restored for your network':
      return tx('priorities', 'priorityDiagnostics.restoredForYourNetwork');
  }
}

export function phaseLabel(phase: Watch['phase']): string {
  switch (phase) {
    case 'Watching':
      return tx('priorities', 'priorityWatch.watching');
    case 'Complete':
      return tx('priorities', 'priorityWatch.complete');
    case 'Interrupted':
      return tx('priorities', 'priorityWatch.interrupted');
    case 'Cancelled':
      return tx('priorities', 'priorityCheck.cancelled');
  }
}

export function modeLabel(mode: 'off' | 'observe' | 'background'): string {
  switch (mode) {
    case 'off':
      return tx('priorities', 'priorityActivity.off');
    case 'observe':
      return tx('priorities', 'priorityMatch.observe');
    case 'background':
      return tx('priorities', 'priorityMatch.background');
  }
}
