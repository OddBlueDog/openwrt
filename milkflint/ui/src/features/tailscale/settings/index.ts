// Each block's own settings, by its id; a block that's only a switch has none.
import type { ComponentType } from 'react';
import type { BrickId } from '../bricks/brick';
import { AdminSettings, DnsSettings, SshSettings } from './access';
import { ExitSettings, ReachSettings, RoutesSettings } from './out';
import type { PartProps } from './part';
import { ShareSettings } from './share';

export const brickSettings: Partial<Record<BrickId, ComponentType<PartProps>>> = {
  share: ShareSettings,
  'serve-dns': DnsSettings,
  admin: AdminSettings,
  ssh: SshSettings,
  reach: ReachSettings,
  'accept-routes': RoutesSettings,
  'use-exit': ExitSettings,
};
