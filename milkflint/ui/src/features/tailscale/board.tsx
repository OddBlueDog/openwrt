import { tx } from '@/i18n/core';
// The blocks: two stacks, what the tailnet may use here and what home may
// use there, and kits that put several on at once.
import {
  CheckIcon,
  EarthIcon,
  HouseWifiIcon,
  type LucideIcon,
  MapPinnedIcon,
  NetworkIcon,
  RouterIcon,
  ShieldCheckIcon,
  SquareTerminalIcon,
  TagsIcon,
  TvIcon,
} from 'lucide-react';
import { type ReactElement, useId } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Card, CardContent } from '@/components/ui/card';
import { Switch } from '@/components/ui/switch';
import { cn } from '@/lib/utils';
import { bricks } from './bricks';
import { type Brick, type BrickId, turn } from './bricks/brick';
import { hasKit, kits, withKit } from './kits';
import { BrickMark, OutLink, StateLine } from './parts';
import { brickSettings } from './settings';
import type { PartProps } from './settings/part';
import { consoleLink } from './view';

const icons: Record<BrickId, LucideIcon> = {
  share: HouseWifiIcon,
  'offer-exit': EarthIcon,
  'serve-dns': ShieldCheckIcon,
  admin: RouterIcon,
  ssh: SquareTerminalIcon,
  reach: TvIcon,
  names: TagsIcon,
  'accept-routes': NetworkIcon,
  'use-exit': MapPinnedIcon,
};

/** The blocks the tailnet's admin has to approve before they do anything. */
const APPROVED: ReadonlySet<BrickId> = new Set(['share', 'offer-exit']);

function BrickRow({ brick, ...part }: PartProps & { brick: Brick }): ReactElement {
  const id = useId();
  const { form, data, status, errors, set } = part;
  const on = form[brick.key];
  const Settings = brickSettings[brick.id];
  // how it's doing is about what's saved: a block just turned on isn't doing anything yet
  const live = on && data.form.enabled && data.form[brick.key] && status?.state === 'running' ? status : undefined;
  const state = live === undefined ? undefined : brick.state?.(data.form, live, data);
  const approve = state?.tone === 'wait' && APPROVED.has(brick.id);
  const link = consoleLink(form, 'machine', status);
  return (
    <li className="flex gap-3.5 py-4" aria-labelledby={`${id}-title`}>
      <BrickMark icon={icons[brick.id]} on={on} />
      <div className="flex min-w-0 flex-1 flex-col gap-3">
        <div className="flex items-start justify-between gap-4">
          <div className="min-w-0">
            <h3 id={`${id}-title`} className="text-sm font-semibold">
              {brick.title}
            </h3>
            <p id={`${id}-text`} className="mt-0.5 text-sm text-muted-foreground">
              {brick.description}
            </p>
          </div>
          <Switch
            checked={on}
            aria-labelledby={`${id}-title`}
            aria-describedby={errors[brick.key] === undefined ? `${id}-text` : `${id}-error`}
            onCheckedChange={(v) => {
              set(turn(brick, v, form, data));
            }}
          />
        </div>
        {errors[brick.key] !== undefined && (
          <p id={`${id}-error`} role="alert" className="text-xs font-medium text-destructive">
            {errors[brick.key]}
          </p>
        )}
        {state !== undefined && (
          <StateLine state={state}>
            {approve &&
              (link === undefined ? (
                tx('tailscale', 'board.approveItOnYourControlServer')
              ) : (
                <OutLink href={link}>{tx('tailscale', 'board.approveItInTheAdminConsole')}</OutLink>
              ))}
          </StateLine>
        )}
        {on && Settings !== undefined && <Settings {...part} />}
      </div>
    </li>
  );
}

function Stack({
  side,
  title,
  description,
  ...part
}: PartProps & { side: Brick['side']; title: string; description: string }): ReactElement {
  return (
    <Card>
      <CardHeading title={title} description={description} />
      <CardContent>
        <ul className="-my-4 divide-y">
          {bricks
            .filter((b) => b.side === side)
            .map((b) => (
              <BrickRow key={b.id} brick={b} {...part} />
            ))}
        </ul>
      </CardContent>
    </Card>
  );
}

function Kits({ form, data, set }: PartProps): ReactElement {
  return (
    <section aria-labelledby="tailscale-kits" className="flex flex-col gap-2">
      <h2 id="tailscale-kits" className="text-sm font-medium">
        {tx('tailscale', 'board.startWithAKitOrPickYour')}
      </h2>
      <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
        {kits.map((k) => {
          const has = hasKit(k, form);
          return (
            <button
              key={k.id}
              type="button"
              disabled={has}
              onClick={() => {
                set(withKit(k, form, data));
              }}
              className={cn(
                'flex min-w-0 flex-col gap-1 rounded-lg border bg-card px-4 py-3 text-left transition-colors duration-fast',
                has ? 'border-border' : 'cursor-pointer border-rule hover:border-primary/50 hover:bg-accent',
              )}
            >
              <span className="flex items-center gap-1.5 text-sm font-semibold">
                {k.title}
                {has && <CheckIcon className="size-4 text-success" aria-label={tx('tailscale', 'board.inPlace')} />}
              </span>
              <span className="text-xs text-muted-foreground">{k.description}</span>
            </button>
          );
        })}
      </div>
    </section>
  );
}

export function Board(part: PartProps): ReactElement {
  return (
    <>
      <Kits {...part} />
      <div className="grid items-start gap-4 xl:grid-cols-2">
        <Stack
          {...part}
          side="in"
          title={tx('tailscale', 'board.letMyTailnetIn')}
          description={tx('tailscale', 'board.whatYourDevicesElsewhereCanUseHere')}
        />
        <Stack
          {...part}
          side="out"
          title={tx('tailscale', 'board.letMyHomeOut')}
          description={tx('tailscale', 'board.whatYourDevicesHereCanUseElsewhere')}
        />
      </div>
    </>
  );
}
