import { type ReactElement, useId, useState } from 'react';
import { use } from 'react';
import { Input } from '@/components/ui/input';
import { Select, SelectTrigger, SelectValue, SelectContent, SelectItem } from '@/components/ui/select';
import { markingLabel, priorityMap, wifiPriority } from './priority-match';
import { PriorityOrder } from './priority-order';
import { MarkLookup } from './priority-overview';
import { MapContext } from './priority-map-context';
import { priorities, protocols, type Service } from './priority-presets';

const title = (s: string): string => s.slice(0, 1).toUpperCase() + s.slice(1);
function Choice<T extends string>({
  label,
  help,
  value,
  items,
  change,
}: {
  label: string;
  help?: ReactElement;
  value: T;
  items: readonly T[];
  change: (v: T) => void;
}): ReactElement {
  return (
    <div className="grid min-w-0 gap-1">
      <span className="flex items-center gap-0.5">
        {label}
        {help}
      </span>
      <Select
        value={value}
        onValueChange={(v) => {
          const next = items.find((x) => x === v);
          if (next !== undefined) change(next);
        }}
      >
        <SelectTrigger aria-label={label} className="w-full">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {items.map((x) => (
            <SelectItem key={x} value={x}>
              {x === 'tcp' || x === 'udp' ? x.toUpperCase() : title(x)}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </div>
  );
}

export function SourceChoice({
  any,
  change,
  multiple = false,
}: {
  any: boolean;
  change: (any: boolean) => void;
  multiple?: boolean;
}): ReactElement {
  const specific = multiple ? 'devices or subnets' : 'device or subnet';
  return (
    <Choice
      label="Source"
      items={[specific, 'any device']}
      value={any ? 'any device' : specific}
      change={(v) => {
        change(v === 'any device');
      }}
    />
  );
}

const commonMarks = [0, 1, 8, 32, 34, 46, 48, 56];
const allMarks = [...commonMarks, ...Array.from({ length: 64 }, (_, i) => i).filter((i) => !commonMarks.includes(i))];

export function ExistingMark({
  service,
  change,
  explicit = false,
}: {
  service: Service;
  change: (patch: Partial<Service>) => void;
  explicit?: boolean;
}): ReactElement {
  const [open, setOpen] = useState(false);
  const main = 'Unmarked · main LAN only';
  const value = service.preset === true ? 'main' : String(service.matchDscp ?? 'any');
  const label =
    service.preset === true ? main : service.matchDscp === undefined ? 'Any marking' : markingLabel(service.matchDscp);
  return (
    <div className="grid min-w-0 gap-1">
      <span>Existing DSCP</span>
      <Select
        open={open}
        onOpenChange={setOpen}
        value={value}
        onValueChange={(v) => {
          change({ preset: v === 'main', matchDscp: v === 'any' || v === 'main' ? undefined : Number(v) });
        }}
      >
        <SelectTrigger aria-label="Existing DSCP">
          <SelectValue>{label}</SelectValue>
        </SelectTrigger>
        {open && (
          <SelectContent className="max-h-72">
            <SelectItem value="any">Any marking</SelectItem>
            {!explicit && service.priority === 'gaming' && <SelectItem value="main">{main}</SelectItem>}
            {allMarks.map((n) => (
              <SelectItem key={n} value={String(n)}>
                {markingLabel(n)}
              </SelectItem>
            ))}
          </SelectContent>
        )}
      </Select>
    </div>
  );
}

export function PriorityPreview({ priority }: { priority: Service['priority'] }): ReactElement {
  const { ethernet, maps, shaping } = use(MapContext);
  const output = priorityMap[priority];
  const wifi = wifiPriority(priority, maps);
  return (
    <dl
      aria-label="Priority preview"
      className="grid min-w-0 grid-cols-3 gap-2 rounded-lg bg-muted px-3 py-2 text-xs sm:col-span-2 @min-[45rem]/rules:grid-cols-1 @min-[45rem]/rules:gap-0 @min-[45rem]/rules:divide-y @min-[45rem]/rules:border @min-[45rem]/rules:bg-card @min-[45rem]/rules:py-0 @min-[45rem]/rules:[&_dd]:text-right @min-[45rem]/rules:[&>div]:flex @min-[45rem]/rules:[&>div]:items-center @min-[45rem]/rules:[&>div]:justify-between @min-[45rem]/rules:[&>div]:gap-2 @min-[45rem]/rules:[&>div]:py-2"
    >
      <div>
        <dt className="text-muted-foreground">DSCP</dt>
        <dd className="font-medium">
          {output.code} ({output.dscp})
        </dd>
      </div>
      <div>
        <dt className="text-muted-foreground">CAKE</dt>
        <dd className="font-medium">{shaping ? output.cake : 'Smart Queue off'}</dd>
      </div>
      <div>
        <dt className="text-muted-foreground">{ethernet ? 'Ethernet' : (maps?.length ?? 0) > 0 ? 'Wi-Fi' : 'Wi-Fi default'}</dt>
        <dd className="font-medium wrap-anywhere">{ethernet ? 'No Wi-Fi queue' : wifi}</dd>
      </div>
    </dl>
  );
}

interface ServiceProps {
  service: Service;
  change: (patch: Partial<Service>) => void;
  idPrefix?: string | undefined;
}

export function TrafficFields({ service: r, change, idPrefix }: ServiceProps): ReactElement {
  const generated = useId();
  const id = idPrefix ?? generated;
  return (
    <>
      <label htmlFor={`${id}-subnet`} className={'device' in r ? 'grid min-w-0 gap-1' : 'grid min-w-0 gap-1 sm:col-span-2'}>
        Destination subnet
        <Input
          id={`${id}-subnet`}
          placeholder="Any"
          value={r.subnet}
          onChange={(e) => {
            change({ subnet: e.target.value.trim() });
          }}
        />
      </label>
      <Choice
        label="Protocol"
        items={r.priority === 'gaming' ? ['udp'] : protocols}
        value={r.protocol}
        change={(protocol) => {
          change({ protocol });
        }}
      />
      <label htmlFor={`${id}-source-ports`} className="grid min-w-0 gap-1">
        Source port or range
        <Input
          id={`${id}-source-ports`}
          placeholder="Any"
          value={r.sourcePorts ?? ''}
          onChange={(e) => {
            change({ sourcePorts: e.target.value.trim() });
          }}
        />
      </label>
      <label htmlFor={`${id}-ports`} className="grid min-w-0 gap-1">
        {r.preset === true || (r.ports6 ?? '') !== '' ? 'IPv4 destination port' : 'Destination port or range'}
        <Input
          id={`${id}-ports`}
          placeholder="Any"
          value={r.ports}
          onChange={(e) => {
            change({ ports: e.target.value.trim() });
          }}
        />
      </label>
      {(r.preset === true || (r.ports6 ?? '') !== '') && (
        <label htmlFor={`${id}-ports6`} className="grid min-w-0 gap-1 sm:col-start-2">
          IPv6 destination port
          <Input
            id={`${id}-ports6`}
            value={r.ports6 ?? ''}
            placeholder="Same as IPv4"
            onChange={(e) => {
              change({ ports6: e.target.value.trim() });
            }}
          />
        </label>
      )}
    </>
  );
}

export function MarkFields({ service: r, change }: ServiceProps): ReactElement {
  const { maps, ethernet } = use(MapContext);
  return (
    <>
      <Choice
        label="Priority"
        help={<PriorityOrder priority={r.priority} ethernet={ethernet} maps={maps} />}
        items={priorities}
        value={r.priority}
        change={(priority) => {
          change({
            priority,
            ...(priority === 'gaming' ? { protocol: 'udp' } : { preset: false, ...(r.preset === true ? { matchDscp: 0 } : {}) }),
          });
        }}
      />
      <ExistingMark service={r} change={change} />
      <p className="text-xs text-muted-foreground sm:col-span-2">
        {r.preset === true
          ? 'After overrides and device trust, only unmarked packets on the main LAN qualify.'
          : r.matchDscp === undefined
            ? 'Replaces any existing marking on matching packets, including guest traffic.'
            : 'Only packets arriving with ' +
              (r.matchDscp === 0 ? 'DSCP 0' : markingLabel(r.matchDscp)) +
              ' qualify, including guest traffic.'}
      </p>
      <PriorityPreview priority={r.priority} />
      <MarkLookup
        apply={(mark) => {
          change({ preset: false, matchDscp: mark });
        }}
      />
    </>
  );
}

export function ServiceFields(props: ServiceProps): ReactElement {
  return (
    <>
      {/* priority first: Gaming limits the protocol to UDP */}
      <MarkFields {...props} />
      <TrafficFields {...props} />
    </>
  );
}
