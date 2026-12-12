import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { type ReactElement, useState } from 'react';
import { afterEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { keyError } from '@/features/wifi/security';
import { CredsFields } from '@/features/wifi-guest/creds-fields';
import { renderWithProviders } from './render';

const saved = { ssid: 'Visitors', encryption: 'sae', cipher: '', key: 'example password' };

function Harness(): ReactElement {
  const [creds, setCreds] = useState(saved);
  return (
    <TooltipProvider>
      <CredsFields
        at="guest"
        creds={creds}
        saved={saved}
        ssidError={undefined}
        keyError={keyError(creds.encryption, creds.key)}
        aps={['guest_radio0']}
        onChange={setCreds}
      />
    </TooltipProvider>
  );
}

afterEach(async () => {
  await cleanup();
  await page.viewport(1400, 1000);
});

for (const width of [375, 1280]) {
  test('open Wi-Fi warns, disables Password and hides the draft at ' + String(width) + ' px', async () => {
    await page.viewport(width, 850);
    const screen = await renderWithProviders(<Harness />);
    const password = screen.getByLabelText('Password', { exact: true });
    const security = screen.getByRole('combobox', { name: 'Security' });
    const generate = screen.getByRole('button', { name: 'Make up a new password' });
    await expect.element(password).toBeVisible();
    expect(security.element().getBoundingClientRect().top).toBeLessThan(password.element().getBoundingClientRect().top);
    await password.fill('temporary draft');
    await screen.getByRole('button', { name: 'Show password' }).click();
    await security.click();
    await page.getByRole('option', { name: 'Open (no password)' }).click();
    await expect.element(password).toBeDisabled();
    await expect.element(password).toHaveValue('');
    await expect.element(password).toHaveAttribute('placeholder', 'No password on open Wi-Fi');
    await expect.element(security).toHaveAttribute('aria-describedby', 'guest-security-warning');
    await vi.waitFor(() => {
      expect(screen.getByRole('status').element().textContent).toContain('Anyone nearby can join.');
    });
    expect(generate.query()).toBeNull();
    expect(screen.getByRole('button', { name: /Show password|Hide password/ }).query()).toBeNull();
    expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(width);
    await security.click();
    await page.getByRole('option', { name: 'WPA3 only' }).click();
    await expect.element(password).toBeEnabled();
    await expect.element(password).toHaveAttribute('type', 'password');
    await expect.element(password).toHaveValue('temporary draft');
    expect(screen.getByRole('status').query()).toBeNull();
    await password.fill('short');
    await expect.element(password).toHaveAttribute('aria-invalid', 'true');
    await generate.click();
    await expect.element(password).toHaveAttribute('aria-invalid', 'false');
  });
}
