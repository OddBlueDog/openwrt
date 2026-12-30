// Run every registered feature against the same captured OpenWrt replies as
// the local demo. The real loaders and Zod parsers run, without a live router.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { PageBoundary } from '@/components/page-boundary';
import { FakeRouter, installFakeRouter } from '@/demo/fake-router';
import { recordingSchema } from '@/demo/recording';
import { featureById } from '@/features';
import { featureIds } from '@/features/ids';
import { useRoute } from '@/lib/router';
import type { ReactElement } from 'react';
import { getSessionId, setSessionId } from '@/lib/ubus';
import recordingText from '../../demo/recording.json?raw';
import { renderWithProviders } from './render';

const recording = recordingSchema.parse(JSON.parse(recordingText));
const original = { fetch: window.fetch.bind(window), xhr: window.XMLHttpRequest, session: getSessionId() };
afterEach(async () => {
  await cleanup();
  window.fetch = original.fetch;
  window.XMLHttpRequest = original.xhr;
  setSessionId(original.session);
  vi.restoreAllMocks();
});

// Follow the same route changes as the shell, including old bookmarks.
function CurrentPage(): ReactElement {
  const Page = featureById(useRoute()).page;
  return <Page />;
}

test.each(featureIds)('%s can open and recover from a lost refresh without changing router settings', async (id) => {
  const router = new FakeRouter(recording);
  const calls = vi.spyOn(router, 'answer');
  const available = vi.spyOn(router, 'reachable');
  installFakeRouter(router);
  setSessionId('de000000000000000000000000000000');

  const screen = await renderWithProviders(
    <TooltipProvider>
      <PageBoundary>
        <main>
          <CurrentPage />
        </main>
      </PageBoundary>
    </TooltipProvider>,
    { path: '/' + id },
  );
  const ready = async () => {
    await vi.waitFor(
      () => {
        const words = document.querySelector('main')?.innerText.trim() ?? '';
        expect(words.length).toBeGreaterThan(0);
        expect(screen.client.isFetching()).toBe(0);
        // Query completion precedes React committing the refreshed view.
        expect(words).not.toMatch(/couldn.t load the settings|something went wrong/i);
      },
      { timeout: 4000, interval: 35 },
    );
    const words = document.body.innerText;
    expect(words).not.toMatch(/\b(?:NaN|undefined|Invalid Date)\b|\[object Object\]/);
    expect(words).not.toContain('You have unsaved changes.');
  };
  await ready();
  // One failed refresh, as when the browser loses its connection to the
  // router. Recovery must not require a new tab or reset the saved settings.
  available.mockReturnValue(false);
  await screen.client.invalidateQueries();
  available.mockReturnValue(true);
  await screen.client.invalidateQueries();
  await ready();
  if (id === 'https') expect(location.hash).toBe('#/admin-password/https');
  if (id === 'radar-scan') expect(location.hash).toBe('#/wifi-scan/radar');
  const changed = calls.mock.calls.filter(
    ([object, method]) => object === 'uci' && !['get', 'changes', 'configs', 'state'].includes(method),
  );
  expect(changed).toEqual([]);
});
