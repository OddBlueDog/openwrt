// Which of the two comes first where Ethernet and Wi-Fi want the same of the
// router's four CPUs (milkflint.steering.priority; Performance Tuning's
// Priority). Wi-Fi, the default (unset): its driver's threads may use every
// CPU, and CAKE takes grouped packets whole from a lower speed. Ethernet: CPU
// 0 does the wired ports' work alone, and CAKE splits grouped packets up.
// packet-steering.sh places the threads; Smart Queue's automatic choices
// follow it here (features/sqm/gso.ts and multi-queue.ts), and first boot has
// the default's (uci-defaults.sh).
import { type Section, str } from '@/lib/api/uci';

export type Priority = 'ethernet' | 'wifi';

export const priorities: readonly Priority[] = ['wifi', 'ethernet'];

/** milkflint.steering.priority as the router reads it: anything but "ethernet" is Wi-Fi */
export function priorityOf(value: string | undefined): Priority {
  return value === 'ethernet' ? 'ethernet' : 'wifi';
}

/** milkflint.steering.priority for a choice; undefined: unset, the default */
export function priorityValue(priority: Priority): string | undefined {
  return priority === 'ethernet' ? 'ethernet' : undefined;
}

/** The priority saved in milkflint's config. */
export function savedPriority(milkflint: readonly Section[] | undefined): Priority {
  return priorityOf(
    str(
      milkflint?.find((s) => s['.name'] === 'steering'),
      'priority',
    ),
  );
}
