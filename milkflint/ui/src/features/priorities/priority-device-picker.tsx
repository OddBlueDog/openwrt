import { PlusIcon, SearchIcon, XIcon } from 'lucide-react';
import { type ReactElement, useId, useRef, useState } from 'react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Textarea } from '@/components/ui/textarea';
import { cn } from '@/lib/utils';
import { deviceLabel } from '../clients/model';
import { deviceFor, matchesDevice, parseDeviceInput, type PriorityDevice } from './priority-devices';

interface Props {
  devices: PriorityDevice[];
  selected: string[];
  onSelect: (addresses: string[]) => void;
  input: string;
  onInput: (value: string) => void;
  individual?: boolean;
}

export function PriorityDevicePicker({ devices, selected, onSelect, input, onInput, individual = false }: Props): ReactElement {
  const id = useId();
  const box = useRef<HTMLTextAreaElement>(null);
  const [search, setSearch] = useState('');
  const [attempted, setAttempted] = useState(false);
  const shown = devices.filter((d) => matchesDevice(d, search));
  const batch =
    individual && input.includes('/')
      ? { add: [], error: 'Use an individual IP or MAC address.' }
      : parseDeviceInput(input, selected);
  const remove = (address: string): void => {
    onSelect(selected.filter((x) => x !== address));
  };
  const add = (): void => {
    if (batch.add.length === 0) {
      setAttempted(true);
    } else {
      onSelect([...selected, ...batch.add]);
      onInput('');
      setAttempted(false);
    }
    box.current?.focus();
  };
  const invalid = attempted && batch.error !== undefined;
  return (
    <div className="grid min-w-0 gap-3">
      {devices.length > 0 && (
        <fieldset className="grid min-w-0 gap-2">
          <legend className="mb-1 font-medium">Known devices</legend>
          <div className="relative">
            <SearchIcon aria-hidden className="pointer-events-none absolute top-2.5 left-3 size-4 text-muted-foreground" />
            <Input
              type="search"
              aria-label="Search known devices"
              placeholder="Search by name, IP or MAC"
              value={search}
              className="pl-9"
              onChange={(event) => {
                setSearch(event.target.value);
              }}
            />
          </div>
          <div className="max-h-54 divide-y overflow-y-auto rounded-lg border bg-card">
            {shown.length === 0 && (
              <p className="px-3 py-2 text-muted-foreground">No devices match. You can add an address below.</p>
            )}
            {shown.map((d) => {
              const checked = selected.includes(d.mac);
              return (
                <label
                  key={d.mac}
                  htmlFor={id + d.mac}
                  aria-label={deviceLabel(d.name) + ' ' + d.ips.join(' ') + ' ' + d.mac}
                  className={cn('flex cursor-pointer items-center gap-3 px-3 py-2 hover:bg-accent', checked && 'bg-primary/5')}
                >
                  <input
                    type="checkbox"
                    id={id + d.mac}
                    checked={checked}
                    className="size-4 shrink-0 cursor-pointer accent-primary"
                    onChange={(event) => {
                      if (event.target.checked) onSelect([...selected, d.mac]);
                      else remove(d.mac);
                    }}
                  />
                  <span className="min-w-0 flex-1">
                    <span className="block font-medium wrap-anywhere">{deviceLabel(d.name)}</span>
                    <span className="block text-xs wrap-anywhere text-muted-foreground">
                      {d.ips[0]} · {d.mac}
                    </span>
                  </span>
                </label>
              );
            })}
          </div>
          <p className="text-xs text-muted-foreground">Selecting a device uses its MAC address, even if its IP changes.</p>
        </fieldset>
      )}
      <div className="grid min-w-0 gap-1.5">
        <label className="font-medium" htmlFor={id}>
          {individual ? 'Add by IP or MAC address' : 'Add by IP, MAC or subnet'}
        </label>
        <div className="flex items-start gap-2">
          <Textarea
            ref={box}
            id={id}
            rows={1}
            maxLength={4096}
            value={input}
            className="min-h-9 min-w-0 flex-1 py-1.5"
            aria-invalid={invalid}
            aria-describedby={id + '-help' + (invalid ? ' ' + id + '-error' : '')}
            placeholder={individual ? '192.168.1.51' : '192.168.1.51 or 192.168.2.0/24'}
            onChange={(event) => {
              onInput(event.target.value);
              setAttempted(false);
            }}
            onKeyDown={(event) => {
              if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
                event.preventDefault();
                add();
              }
            }}
          />
          <Button type="button" variant="outline" disabled={input.trim() === ''} onClick={add}>
            <PlusIcon aria-hidden />
            Add
          </Button>
        </div>
        <p id={id + '-help'} className="text-xs text-muted-foreground">
          Press Enter or Add. Separate entries with commas or new lines.
        </p>
        {invalid && (
          <p id={id + '-error'} role="alert" className="text-xs wrap-anywhere text-destructive">
            {batch.error}
          </p>
        )}
      </div>
      {selected.length > 0 && (
        <div className="grid min-w-0 gap-1.5">
          <p className="font-medium" aria-live="polite">
            Selected ({selected.length})
          </p>
          <ul className="flex max-h-28 flex-wrap gap-1.5 overflow-y-auto">
            {selected.map((address) => {
              const d = deviceFor(devices, address);
              const label =
                d?.name === undefined ? address : d.name + ' · ' + (d.mac === address ? (d.ips[0] ?? address) : address);
              return (
                <li key={address} className="max-w-full">
                  <button
                    type="button"
                    aria-label={'Remove ' + label}
                    title={address}
                    onClick={() => {
                      remove(address);
                    }}
                    className="flex max-w-full cursor-pointer items-center gap-1.5 rounded-lg border border-rule bg-card px-2.5 py-1.5 text-xs hover:bg-accent"
                  >
                    <span className="min-w-0 text-left wrap-anywhere">{label}</span>
                    <XIcon aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
                  </button>
                </li>
              );
            })}
          </ul>
        </div>
      )}
    </div>
  );
}
