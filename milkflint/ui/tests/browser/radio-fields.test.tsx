// A band's radio fields on Networks & radios: 2.4 GHz's Stay at 40 MHz shows
// only at 40 MHz, with what the radio runs now when 802.11's coexistence
// rules dropped it to 20 MHz; and a Wi-Fi mode that keeps out devices older
// than a network on the band shows (a subnet's Wi-Fi standard) warns that no
// device could join that network.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { type ReactElement, useState } from 'react';
import { afterEach, expect, test } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { airtimeBandDefaults } from '@/features/wifi/airtime';
import type { RadioForm, RadioOptions } from '@/features/wifi/model';
import { MURU_DEFAULTS } from '@/features/wifi/muru';
import { RadioFields } from '@/features/wifi/radio-card';
import { twtOf } from '@/features/wifi/twt';
import { renderWithProviders } from './render';

function band(b: string, more: Partial<RadioForm> = {}): RadioForm {
  return {
    radio: b === '2g' ? 'radio0' : 'radio1',
    band: b,
    enabled: true,
    channel: b === '2g' ? '6' : '36',
    modePrefix: 'HE',
    width: b === '2g' ? '40' : '80',
    requireMode: '',
    force40: false,
    txpower: '',
    allowDfs: true,
    iface: `default_${b === '2g' ? 'radio0' : 'radio1'}`,
    ssid: 'home',
    encryption: 'sae-mixed',
    cipher: '',
    key: 'correct horse',
    hidden: false,
    randomBssid: false,
    beamforming: true,
    muMimo: true,
    spr: { mode: 'auto', threshold: -72 },
    qosMap: '',
    twt: twtOf(undefined, () => undefined),
    holdBack: 'short',
    airtime: true,
    airtimeBands: { ...airtimeBandDefaults(b), auto: 'balanced' },
    multicastToUnicast: false,
    muru: { ...MURU_DEFAULTS },
    ...more,
  };
}

const options = (olderNets: RadioOptions['olderNets'] = []): RadioOptions => ({
  channels: [],
  txpowers: [],
  htmodes: undefined,
  dfs: [],
  cacMs: {},
  dfsState: {},
  spr: undefined,
  twtLimits: false,
  muru: undefined,
  olderNets,
});

function Harness({ start, live, older }: { start: RadioForm; live?: string; older?: RadioOptions['olderNets'] }): ReactElement {
  const [form, setForm] = useState(start);
  return (
    <TooltipProvider>
      <RadioFields
        form={form}
        options={options(older)}
        rules={undefined}
        liveHtmode={live}
        onChange={(key, value) => {
          setForm((prev) => ({ ...prev, [key]: value }));
        }}
      />
      <output data-testid="form">{JSON.stringify({ force40: form.force40, width: form.width })}</output>
    </TooltipProvider>
  );
}

afterEach(async () => {
  await cleanup();
});

test('2.4 GHz at 40 MHz: Stay at 40 MHz, with the 20 MHz it runs at now', async () => {
  const screen = await renderWithProviders(<Harness start={band('2g')} live="HE20" />);
  const stay = screen.getByRole('switch', { name: 'Stay at 40 MHz' });
  await expect.element(stay).toHaveAttribute('aria-checked', 'false');
  await expect.element(screen.getByText(/Running at 20 MHz now: it found other networks nearby/)).toBeVisible();
  await stay.click();
  await expect.element(stay).toHaveAttribute('aria-checked', 'true');
  await expect.element(screen.getByTestId('form')).toHaveTextContent(JSON.stringify({ force40: true, width: '40' }));
  await expect.element(screen.getByText('Running at 20 MHz now.')).toBeVisible();
});

test('no Stay at 40 MHz at 20 MHz, or on 5 GHz; none of the 20 MHz note while it runs at 40', async () => {
  const at20 = await renderWithProviders(<Harness start={band('2g', { width: '20' })} live="HE20" />);
  await expect.element(at20.getByRole('switch', { name: 'Stay at 40 MHz' })).not.toBeInTheDocument();
  await cleanup();
  const five = await renderWithProviders(<Harness start={band('5g', { width: '40' })} live="HE40" />);
  await expect.element(five.getByRole('switch', { name: 'Stay at 40 MHz' })).not.toBeInTheDocument();
  await cleanup();
  const running = await renderWithProviders(<Harness start={band('2g')} live="HE40" />);
  await expect.element(running.getByRole('switch', { name: 'Stay at 40 MHz' })).toBeVisible();
  await expect.element(running.getByText(/Running at/)).not.toBeInTheDocument();
});

test('a Wi-Fi mode that keeps out a Wi-Fi 4 network’s devices warns; one that lets them join doesn’t', async () => {
  const older = [{ ssid: 'Cameras', standard: 'n' as const }];
  const strict = await renderWithProviders(<Harness start={band('5g', { requireMode: 'ac' })} older={older} />);
  await expect.element(strict.getByText(/Cameras shows only Wi-Fi 4: with this mode, no device can join it/)).toBeVisible();
  await expect.element(strict.getByRole('link', { name: 'Subnets & VLANs' })).toBeVisible();
  await cleanup();
  const everyone = await renderWithProviders(<Harness start={band('5g')} older={older} />);
  await expect.element(everyone.getByText(/no device can join/)).not.toBeInTheDocument();
});
