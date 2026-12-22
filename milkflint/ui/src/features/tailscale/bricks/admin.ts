// Router admin access: this page, LuCI and SSH, from the tailnet.
import type { Brick } from './brick';

export const admin: Brick = {
  id: 'admin',
  side: 'in',
  key: 'admin',
  title: 'Manage the router',
  description: 'Open these pages from anywhere in your tailnet. The router’s password still applies.',
  // shared USB drives answer at the main network's address only (features/storage/init)
  adds: (f) =>
    `Your tailnet may open the router’s own services: these pages, LuCI and SSH${f.share && f.shareNets.includes('lan') ? ', and shared USB drives at its home address' : ''}.`,
  without: 'Your tailnet can’t open this router’s pages.',
  zone: () => ({ input: 'ACCEPT' }),
};
