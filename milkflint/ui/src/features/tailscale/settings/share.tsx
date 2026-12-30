import { tx } from '@/i18n/core';
// What's shared with the tailnet: the router's networks, and other ranges it
// reaches.
import { PlusIcon, XIcon } from 'lucide-react';
import { type ReactElement, useId, useState } from 'react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { MoreSettings } from '@/components/more-settings';
import { rangeError } from '../model';
import { NetworkPicks } from '../parts';
import type { PartProps } from './part';

/** Ranges the router reaches that aren't a network of its own: added one by one, each checked as it goes in. */
function Ranges({ value, onChange }: { value: readonly string[]; onChange: (v: string[]) => void }): ReactElement {
  const id = useId();
  const [draft, setDraft] = useState('');
  const [error, setError] = useState<string>();
  const add = (): void => {
    const range = draft.trim();
    if (range === '') return;
    const wrong = value.includes(range) ? tx('tailscale', 'share.itsInTheListAlready') : rangeError(range);
    setError(wrong);
    if (wrong !== undefined) return;
    onChange([...value, range]);
    setDraft('');
  };
  return (
    <div className="flex flex-col gap-2">
      {value.length > 0 && (
        <ul aria-label={tx('tailscale', 'share.otherAddressesShared')} className="flex flex-wrap gap-2">
          {value.map((r) => (
            <li key={r} className="inline-flex items-center gap-1 rounded-md border py-0.5 pr-0.5 pl-2 font-mono text-xs">
              {r}
              <button
                type="button"
                aria-label={tx('tailscale', 'share.stopSharing', { r })}
                className="flex size-6 cursor-pointer items-center justify-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground"
                onClick={() => {
                  onChange(value.filter((x) => x !== r));
                }}
              >
                <XIcon className="size-3.5" />
              </button>
            </li>
          ))}
        </ul>
      )}
      <form
        className="flex gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          add();
        }}
      >
        <Input
          id={id}
          value={draft}
          placeholder={tx('tailscale', 'share.1921681001Or100')}
          aria-label={tx('tailscale', 'share.addressOrRangeToShare')}
          aria-invalid={error === undefined ? undefined : true}
          aria-describedby={`${id}-say`}
          autoComplete="off"
          className="font-mono"
          onChange={(e) => {
            setDraft(e.target.value);
            setError(undefined);
          }}
        />
        <Button type="submit" variant="outline" disabled={draft.trim() === ''}>
          <PlusIcon />
          {tx('tailscale', 'share.add')}
        </Button>
      </form>
      <p
        id={`${id}-say`}
        role={error === undefined ? undefined : 'alert'}
        className={error === undefined ? 'text-xs text-muted-foreground' : 'text-xs font-medium text-destructive'}
      >
        {error ?? tx('tailscale', 'share.anythingElseTheRouterReachesSuchAs')}
      </p>
    </div>
  );
}

export function ShareSettings({ form, data, errors, set }: PartProps): ReactElement {
  const count = form.shareRanges.length;
  return (
    <>
      <NetworkPicks
        label={tx('tailscale', 'share.networksToShare')}
        networks={data.networks}
        value={form.shareNets}
        error={errors['shareNets']}
        onChange={(shareNets) => {
          set({ shareNets });
        }}
      />
      <MoreSettings
        title={tx('tailscale', 'share.otherAddresses')}
        layout="stacked"
        summary={count === 0 ? undefined : tx('tailscale', 'share.shared', { count: String(count) })}
        forceOpen={errors['shareRanges'] !== undefined}
      >
        <Ranges
          value={form.shareRanges}
          onChange={(shareRanges) => {
            set({ shareRanges });
          }}
        />
        {errors['shareRanges'] !== undefined && (
          <p role="alert" className="text-xs font-medium text-destructive">
            {errors['shareRanges']}
          </p>
        )}
      </MoreSettings>
    </>
  );
}
