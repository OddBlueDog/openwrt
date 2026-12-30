// Exercise the pages through the real batched ubus client and capture writes.
import { fakeRouter } from '../fake-router';
import type { Section } from '@/lib/api/uci';

interface Call {
  method: string;
  params: Record<string, unknown>;
}

export function settingsRouter(
  configs: Record<string, Section[]>,
  reply?: Parameters<typeof fakeRouter>[1],
): { sent: Call[]; restore: () => void } {
  const sent: Call[] = [];
  const router = fakeRouter(configs, (method, params) => {
    sent.push({ method, params });
    const answer = reply?.(method, params);
    if (answer !== undefined) return answer;
    if (method === 'uci.changes') return [0, { changes: {} }];
    if (method.startsWith('uci.') && method !== 'uci.get') return [0];
    return undefined;
  });
  return { sent, restore: router.restore };
}
