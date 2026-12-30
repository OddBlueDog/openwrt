// "Coordinate from here" on the test bench: why it failed, until it goes through.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { BenchView } from '@/features/test-bench/bench-view';
import { benchMember } from '@/features/test-bench/member';
import { renderWithProviders } from './render';

afterEach(cleanup);

test('a take-over that fails says why, and one that goes through clears it', async () => {
  const member = benchMember();
  const state = {
    ...member.getState(),
    me: 'a1',
    poll: {
      bench: { id: 'b1', name: 'Test bench', coordinator: 'gone' },
      members: [{ id: 'a1', name: 'Mac', ip: '192.168.1.10', seen_ms: 0 }],
    },
  };
  const onTakeOver = vi.fn(() => Promise.reject(new Error('this device has left the bench')));
  const admin = { token: 't', code: '123456', codeDisabled: false, onNewCode: () => Promise.resolve(), onTakeOver };
  const screen = await renderWithProviders(<BenchView member={member} state={state as never} admin={admin} />);
  const button = screen.getByRole('button', { name: 'Coordinate from here' });
  await button.click();
  await expect.element(screen.getByText('this device has left the bench')).toBeVisible();
  onTakeOver.mockImplementation(() => Promise.resolve() as Promise<never>);
  await button.click();
  await expect.element(screen.getByText('this device has left the bench')).not.toBeInTheDocument();
});
