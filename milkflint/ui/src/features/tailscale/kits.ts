// Kits: blocks that go together for something people want, put on at once.
// A kit only fills the form in; nothing changes until it's saved.
import type { BrickId, Ground } from './bricks/brick';
import { turn } from './bricks/brick';
import { bricks } from './bricks';
import type { TailscaleForm } from './model';

export interface Kit {
  id: string;
  title: string;
  description: string;
  bricks: readonly BrickId[];
  /** settings inside its blocks */
  with?: Partial<TailscaleForm>;
}

export const kits: readonly Kit[] = [
  {
    id: 'home-from-away',
    title: 'Home from anywhere',
    description: 'Reach your devices at home and this router’s pages, with your ad blocking.',
    bricks: ['share', 'serve-dns', 'admin'],
  },
  {
    id: 'safe-travel',
    title: 'Safer on the road',
    description: 'Send your phone’s internet through home.',
    bricks: ['offer-exit', 'serve-dns'],
  },
  {
    id: 'two-homes',
    title: 'Join two homes',
    description: 'Devices at both reach each other.',
    bricks: ['share', 'reach', 'names', 'accept-routes'],
  },
  {
    id: 'out-elsewhere',
    title: 'Come out elsewhere',
    description: 'Send home’s internet through another device.',
    bricks: ['use-exit'],
    with: { killSwitch: true },
  },
];

const inKit = (kit: Kit) => bricks.filter((b) => kit.bricks.includes(b.id));

/** The form with a kit's blocks on; the others stay as they are, but for one a kit's block can't stand beside. */
export function withKit(kit: Kit, form: TailscaleForm, ground: Ground): TailscaleForm {
  return inKit(kit).reduce((f, b) => (f[b.key] ? f : turn(b, true, f, ground)), { ...form, ...kit.with });
}

/** Every block of the kit is on. */
export function hasKit(kit: Kit, form: TailscaleForm): boolean {
  return inKit(kit).every((b) => form[b.key]);
}
