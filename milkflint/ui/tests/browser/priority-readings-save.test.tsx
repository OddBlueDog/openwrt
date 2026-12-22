// The readings across this page's own save: what the queues show stays up
// while the histories are dropped, and the installation the save brings is
// the new baseline. Any other new installation still pauses the matches.
import { afterEach, expect, test, vi } from 'vitest';
import type { Locator } from 'vitest/browser';
import type { ReactElement } from 'react';
import { cleanup } from 'vitest-browser-react';
import * as api from '@/features/priorities/api';
import { priorityData } from '@/features/priorities/model';
import { priorityQueries } from '@/features/priorities/queries';
import { newRule } from '@/features/priorities/priority-presets';
import { usePriorityReadings } from '@/features/priorities/use-priority-readings';
import { useQueueReadings } from '@/features/sqm/use-queue-readings';
import type { CakeQdisc } from '@/lib/api/stats';
import { section } from '../uci-fixture';
import { renderWithProviders } from './render';

vi.mock('@/features/priorities/api', { spy: true });
afterEach(async () => {
  await cleanup();
  vi.restoreAllMocks();
});

const data = priorityData({
  sqm: [
    section('queue', 'wan', {
      enabled: '1',
      interface: 'eth1',
      download: '800000',
      upload: '60000',
      qdisc: 'cake',
      script: 'layer_cake.qos',
      iqdisc_opts: 'diffserv4 wash',
      eqdisc_opts: 'diffserv4',
      squash_ingress: '0',
    }),
  ],
  firewall: [section('defaults', 'cfg01')],
  milkflint: [
    section('cake', 'cake', { dscp_restore: '1' }),
    section('priorities', 'priorities', {
      enabled: '1',
      automatic: '0',
      custom: '1',
      rules: JSON.stringify([{ ...newRule('192.168.1.10'), name: 'TV', priority: 'video', ports: '443', protocol: 'tcp' }]),
    }),
  ],
  wanDevice: 'eth1',
  wanProto: 'dhcp',
  devices: ['eth1'],
});

function cake(i: number): CakeQdisc {
  return {
    kind: 'cake',
    dev: 'ifb4eth1',
    handle: '1:',
    root: true,
    options: { bandwidth: 100000000, diffserv: 'diffserv4', wash: true },
    bytes: i * 225000000,
    tins: Array.from({ length: 4 }, () => ({
      sent_bytes: i * 1000,
      backlog_bytes: 0,
      avg_delay_us: 800,
      peak_delay_us: 2600,
      drops: 0,
      ack_drops: 0,
      ecn_mark: 0,
      target_us: 5000,
    })),
  };
}

async function shows(readings: Locator, text: string): Promise<void> {
  await expect.poll(() => readings.element().textContent).toContain(text);
}

interface Step {
  saving: boolean;
  version: number;
  i: number;
}
// Sample times ahead of the clock, as the visibility tests use: nothing
// expires while the test runs.
let origin = 0;
const at = (i: number) => origin + i * 2000;

function Probe({ saving, version, i }: Step): ReactElement {
  const queues = useQueueReadings(data.sqm, version, saving, { at: at(i), queuesOk: true, qdiscs: [cake(i)] }, undefined);
  const r = usePriorityReadings(data, version, false, saving, queues);
  const shown = r.queues.last ?? r.queues.lines;
  return (
    <output aria-label="readings">
      {[
        'matches ' + r.lan.state,
        r.lan.changed ? 'changed elsewhere' : 'as saved',
        'installation ' + (r.lan.generation ?? 'unknown'),
        'queues ' + r.queues.state,
        shown.Download ? 'download shown' : 'download hidden',
        r.queues.lines.Download ? 'history' : 'no history',
      ].join(' · ')}
    </output>
  );
}

test('a save keeps the queues on screen, and the rules it installs are not a change made elsewhere', async () => {
  origin = performance.now() + 10000;
  vi.mocked(api.getPriorities).mockReturnValue(new Promise(() => undefined));
  const screen = await renderWithProviders(<Probe saving={false} version={1} i={0} />);
  const key = priorityQueries.status().queryKey;
  const answer = (i: number, generation: string | null, hits: number, state: 'active' | 'uncertain' = 'active') => {
    screen.client.setQueryData(key, {
      at: at(i) + 100,
      generation,
      classifier_state: state,
      counters_ok: true,
      devices: [],
      total: 0,
      more: 0,
      hits: { rule_0: hits },
      bytes: { rule_0: hits * 100 },
    });
  };
  const readings = screen.getByLabelText('readings');
  const draw = async (step: Step) => {
    await screen.rerender(<Probe {...step} />);
  };
  answer(0, 'one', 10);
  await draw({ saving: false, version: 1, i: 1 });
  await shows(readings, 'matches Ready · as saved · installation one · queues Ready · download shown · history');

  // Saving: nothing is measured across it, and the queue cards stay.
  await draw({ saving: true, version: 1, i: 2 });
  await shows(readings, 'matches Paused');
  await shows(readings, 'queues Paused · download shown · no history');
  // The settings come back before the save is reported done.
  await draw({ saving: true, version: 2, i: 2 });
  await shows(readings, 'queues Paused · download shown · no history');

  // Done. Answers from before it are left out, and the next one can still
  // name the installation the worker is about to replace.
  await draw({ saving: false, version: 2, i: 2 });
  await shows(readings, 'matches Paused · as saved · installation unknown · queues Paused · download shown');
  answer(3, 'one', 10);
  await draw({ saving: false, version: 2, i: 3 });
  await shows(readings, 'matches Ready · as saved · installation one · queues Ready · download shown');
  // The worker is between installations, then has the saved rules in.
  answer(4, null, 10, 'uncertain');
  await draw({ saving: false, version: 2, i: 4 });
  await shows(readings, 'matches Paused · as saved · installation one');
  answer(5, 'two', 0);
  await draw({ saving: false, version: 2, i: 5 });
  await shows(readings, 'matches Ready · as saved · installation two');
  answer(6, 'two', 4);
  await draw({ saving: false, version: 2, i: 6 });
  await shows(readings, 'matches Ready · as saved · installation two');

  // Long after the save, another installation is someone else's change.
  answer(20, 'three', 0);
  await draw({ saving: false, version: 2, i: 20 });
  await shows(readings, 'matches Paused · changed elsewhere · installation two');
});

test('without a save, a new installation pauses the matches until the settings are read again', async () => {
  origin = performance.now() + 10000;
  vi.mocked(api.getPriorities).mockReturnValue(new Promise(() => undefined));
  const screen = await renderWithProviders(<Probe saving={false} version={1} i={0} />);
  const key = priorityQueries.status().queryKey;
  const answer = (i: number, generation: string) => {
    screen.client.setQueryData(key, {
      at: at(i) + 100,
      generation,
      classifier_state: 'active',
      counters_ok: true,
      devices: [],
      total: 0,
      more: 0,
      hits: { rule_0: i },
    });
  };
  const readings = screen.getByLabelText('readings');
  answer(0, 'one');
  await screen.rerender(<Probe saving={false} version={1} i={1} />);
  await shows(readings, 'matches Ready · as saved · installation one');
  answer(1, 'two');
  await screen.rerender(<Probe saving={false} version={1} i={2} />);
  await shows(readings, 'matches Paused · changed elsewhere · installation one');
  // Reading the settings again releases it, from the next answer on.
  await screen.rerender(<Probe saving={false} version={2} i={2} />);
  answer(3, 'two');
  await screen.rerender(<Probe saving={false} version={2} i={3} />);
  await shows(readings, 'matches Ready · as saved · installation two');
});
