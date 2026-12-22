import { CheckIcon, DownloadIcon, Gamepad2Icon, GlobeIcon, InfoIcon, PhoneIcon, VideoIcon } from 'lucide-react';
import { memo, type ReactElement, use } from 'react';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from '@/components/ui/dialog';
import { cn } from '@/lib/utils';
import { MapContext } from './priority-map-context';
import { priorityMap, wifiQueues } from './priority-match';
import { classNames } from '../sqm/priority-classes';
import { priorities, type Service } from './priority-presets';

const icons = { voice: PhoneIcon, gaming: Gamepad2Icon, video: VideoIcon, normal: GlobeIcon, background: DownloadIcon };
const levels = { Voice: 4, Video: 3, 'Best effort': 2, Bulk: 1, Background: 1 } as const;

function QueueLevel({ queue, label }: { queue: keyof typeof levels | 'Custom map'; label?: string | undefined }): ReactElement {
  if (queue === 'Custom map') return <span>Unknown · custom map</span>;
  const level = levels[queue];
  return (
    <div className="flex flex-col gap-1.5 @min-[40rem]/order:flex-row-reverse @min-[40rem]/order:items-center @min-[40rem]/order:justify-end @min-[40rem]/order:gap-2.5">
      <span>
        {label ?? queue}
        <span className="sr-only">, priority {5 - level} of 4</span>
      </span>
      <span aria-hidden className="grid w-12 max-w-full shrink-0 grid-cols-4 gap-0.5">
        {[1, 2, 3, 4].map((n) => (
          <span key={n} className={cn('h-1 rounded-full', n <= level ? 'bg-current' : 'bg-current/15')} />
        ))}
      </span>
    </div>
  );
}

interface OrderProps {
  priority: Service['priority'];
  maps: string[] | undefined;
  ethernet?: boolean;
  select?: (priority: Service['priority']) => void;
}

export const OrderTable = memo(function OrderTable({ priority, maps, select, ethernet = false }: OrderProps): ReactElement {
  const { shaping } = use(MapContext);
  const rows = priorities.map((key) => ({ key, ...priorityMap[key], wifi: wifiQueues(key, maps) }));
  const multiple = rows.some((row) => row.wifi.length > 1);
  const custom = rows.some((row) => row.wifi[0] !== wifiQueues(row.key, undefined)[0]);
  const overview = select !== undefined;
  return (
    <>
      <div className={cn('@container/order overflow-hidden', overview ? 'border-y' : 'rounded-lg border')}>
        <table aria-label="Priority by queue" className="w-full table-fixed text-left text-xs @min-[32rem]/order:text-sm">
          <thead className="text-xs text-muted-foreground">
            <tr className="[&>th]:px-1 [&>th]:py-2 [&>th]:font-medium @min-[18rem]/order:[&>th]:px-2 @min-[32rem]/order:[&>th]:px-4">
              <th scope="col" className={overview ? 'w-[38%] @min-[36rem]/order:w-[26%]' : 'w-2/5'}>
                Priority{overview && <span className="@min-[36rem]/order:hidden"> · DSCP</span>}
              </th>
              {overview && (
                <th scope="col" className="hidden w-[16%] @min-[36rem]/order:table-cell">
                  DSCP
                </th>
              )}
              <th scope="col">
                {!shaping ? (
                  'With Smart Queue'
                ) : overview ? (
                  <>
                    Internet<span className="hidden @min-[36rem]/order:inline"> · CAKE</span>
                  </>
                ) : (
                  'CAKE'
                )}
              </th>
              <th scope="col">
                {ethernet ? 'Ethernet' : (maps?.length ?? 0) > 0 ? 'Wi-Fi' : 'Wi-Fi default'}
                {overview && !ethernet && <span className="hidden @min-[36rem]/order:inline"> · expected</span>}
              </th>
            </tr>
          </thead>
          <tbody>
            {rows.map(({ key, code, dscp, cake, tin, wifi }) => {
              const selected = key === priority;
              const name = key.slice(0, 1).toUpperCase() + key.slice(1);
              const mark = code + ' (' + String(dscp) + ')';
              const Icon = icons[key];
              const heading = (
                <>
                  <span className="flex items-center gap-1.5 @min-[36rem]/order:gap-2">
                    {overview && (
                      <Icon
                        aria-hidden
                        className={cn('hidden size-4 shrink-0 @min-[36rem]/order:block', !selected && 'text-muted-foreground')}
                      />
                    )}
                    {name}
                    {selected && <CheckIcon aria-hidden className="size-3.5 shrink-0" />}
                  </span>
                  <span
                    className={cn(
                      'block text-xs font-normal tabular',
                      overview && '@min-[36rem]/order:hidden',
                      !selected && 'text-muted-foreground',
                    )}
                  >
                    {mark}
                  </span>
                </>
              );
              return (
                <tr
                  key={key}
                  aria-current={selected}
                  className={cn(
                    'border-t wrap-anywhere [&>*]:px-1 [&>*]:py-2.5 @min-[18rem]/order:[&>*]:px-2 @min-[32rem]/order:[&>*]:px-4',
                    selected && 'bg-primary-subtle text-primary-subtle-foreground',
                    overview &&
                      'relative has-focus-visible:outline-2 has-focus-visible:-outline-offset-2 has-focus-visible:outline-ring',
                    overview && !selected && 'hover:bg-muted/60',
                  )}
                >
                  <th scope="row" className="text-left font-medium">
                    {select ? (
                      <button
                        type="button"
                        className="cursor-pointer text-left after:absolute after:inset-0"
                        aria-pressed={selected}
                        aria-label={name}
                        onClick={() => {
                          select(key);
                        }}
                      >
                        {heading}
                      </button>
                    ) : (
                      heading
                    )}
                  </th>
                  {overview && <td className="hidden tabular @min-[36rem]/order:table-cell">{mark}</td>}
                  <td>
                    <QueueLevel queue={cake} label={overview ? classNames[tin] : undefined} />
                  </td>
                  <td>
                    <div className="grid gap-2">
                      {ethernet ? (
                        'No Wi-Fi queue'
                      ) : (
                        <>
                          {overview && wifi.length > 1 && <span className="font-medium">Varies</span>}
                          {wifi.map((queue) => (
                            <QueueLevel key={queue} queue={queue} />
                          ))}
                        </>
                      )}
                    </div>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      {!overview && (
        <p className="text-sm text-muted-foreground">
          {shaping
            ? 'Voice and Gaming share CAKE’s highest priority.'
            : 'Smart Queue is off, so nothing sorts traffic by mark at your internet connection.'}{' '}
          {ethernet
            ? 'Ethernet has no Wi-Fi category.'
            : multiple
              ? 'Wi-Fi queues vary across your access points.'
              : custom
                ? 'Your Wi-Fi network uses a custom priority map.'
                : 'On Wi-Fi, Gaming and Video share a queue.'}
        </p>
      )}
    </>
  );
});

export function PriorityOrder(props: OrderProps): ReactElement {
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button
          type="button"
          aria-label="Show priority order"
          variant="ghost"
          size="icon"
          className="-my-1 size-7 text-muted-foreground hover:text-foreground"
        >
          <InfoIcon aria-hidden />
        </Button>
      </DialogTrigger>
      <DialogContent className="max-h-[90dvh] auto-rows-max overflow-y-auto p-4 sm:max-w-lg sm:p-6">
        <DialogHeader>
          <DialogTitle>Priority order</DialogTitle>
          <DialogDescription>More bars mean higher priority when the network is busy.</DialogDescription>
        </DialogHeader>
        <OrderTable {...props} />
      </DialogContent>
    </Dialog>
  );
}
