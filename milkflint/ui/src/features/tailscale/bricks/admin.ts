import { tx } from '@/i18n/core';
// Router admin access: this page, LuCI and SSH, from the tailnet.
import type { Brick } from './brick';

export const admin: Brick = {
  id: 'admin',
  side: 'in',
  key: 'admin',
  get title(): string {
    return tx('tailscale', 'admin.manageTheRouter');
  },
  get description(): string {
    return tx('tailscale', 'admin.openThesePagesFromAnywhereInYour');
  },
  // shared USB drives answer at the main network's address only (features/storage/init)
  adds: (f) =>
    tx('tailscale', 'admin.yourTailnetMayOpenTheRoutersOwn', {
      value: f.share && f.shareNets.includes('lan') ? tx('tailscale', 'admin.andSharedUSBDrivesAtItsHome') : '',
    }),
  get without(): string {
    return tx('tailscale', 'admin.yourTailnetCantOpenThisRoutersPages');
  },
  zone: () => ({ input: 'ACCEPT' }),
};
