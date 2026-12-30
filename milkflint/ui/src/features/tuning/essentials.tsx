import { tx } from '@/i18n/core';
// Performance tuning's essentials: how what the ports receive is spread over
// the CPUs (packet steering), and the shortcut for established connections
// (flow offloading, in software or in the chip with WED).
import { pageLink } from '@/lib/router';
import { Link } from '@tanstack/react-router';
import type { ReactElement } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Field } from '@/components/field';
import { Note } from '@/components/note';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import type { NetworkLive } from '@/hooks/use-network-live';
import { formatBitrate } from '@/lib/format';
import { splitHint } from '@/lib/hint';
import { priorities, priorityOf } from '@/lib/steering-priority';
import { RotateCwIcon } from 'lucide-react';
import { explain } from '@/components/explain';
import { NO_SPLIT_GSO_KBIT } from '../sqm/gso';
import { MULTI_QUEUE_PPPOE_KBIT, multiQueueThresholdKbit } from '../sqm/multi-queue';
import type { TuningStatus } from './api';
import {
  defaults,
  priorityLabel,
  queueSwitch,
  type Steering,
  steeringIds,
  type SteeringInUse,
  steeringInUse,
  steeringOptions,
  type TuningData,
  type TuningForm,
} from './model';
import { NowRow } from './now-row';
import { wedNeedsRestart, wedNow } from './wed';

export type SetForm = <K extends keyof TuningForm>(key: K, value: TuningForm[K]) => void;

const rssMissingText = (): string => tx('tuning', 'steering.rssMissing');
const pppoeRssText = (): string => tx('tuning', 'steering.pppoeRss');

/** What Automatic runs, and why when it isn't RSS */
function autoText(inUse: SteeringInUse, line: { pppoe: boolean; rssMissing: boolean }): string {
  if (inUse === 'rss') return 'RSS';
  return line.pppoe ? tx('tuning', 'essentials.rPSAsYourInternetConnectionIsPPPoE') : tx('tuning', 'steering.auto.noRings');
}

function isSteering(v: string): v is Steering {
  return (steeringIds as readonly string[]).includes(v);
}

export function SteeringCard({
  form,
  data,
  live,
  set,
}: {
  form: TuningForm;
  data: TuningData;
  live: NetworkLive | undefined;
  set: SetForm;
}): ReactElement {
  // RSS needs an image whose Ethernet has the four rings; without them the
  // script keeps the RPS layout
  const rssMissing = live !== undefined && live.rss === undefined;
  const line = { pppoe: data.pppoe, rssMissing };
  const queue = queueSwitch(form, data);
  const chosen = steeringOptions[form.steering].description;
  // RSS chosen where it can't be, or can't spread the internet connection
  const status = form.steering !== 'rss' ? undefined : rssMissing ? rssMissingText() : data.pppoe ? pppoeRssText() : undefined;
  return (
    <Card>
      <CardHeading title={tx('tuning', 'now.steering')} description={tx('tuning', 'steering.description')} />
      <CardContent className="divide-y">
        <Field
          id="steering"
          label={tx('tuning', 'steering.layout')}
          hint={splitHint(chosen).lead}
          // the choice isn't in effect, or does little here: say so in every theme
          status={status}
          why={
            <div className="flex flex-col gap-2">
              <ul className="flex flex-col gap-1.5">
                {steeringIds.map((id) => (
                  <li key={id}>
                    <span className="font-medium">{steeringOptions[id].label}.</span>{' '}
                    {id === 'rss' && rssMissing ? rssMissingText() : steeringOptions[id].description}
                  </li>
                ))}
              </ul>
              {
                explain('', [
                  'milkflint.steering.layout',
                  'milkflint.steering.rss',
                  'network.globals.packet_steering',
                  ...(queue === undefined ? [] : [`sqm.${data.sqm?.section ?? '<queue>'}.use_mq`, 'milkflint.cake.multi_queue']),
                ]).why
              }
            </div>
          }
        >
          <Select
            value={form.steering}
            onValueChange={(v) => {
              if (isSteering(v)) set('steering', v);
            }}
          >
            <SelectTrigger id="steering">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {steeringIds.map((id) => (
                <SelectItem key={id} value={id} disabled={id === 'rss' && rssMissing && form.steering !== 'rss'}>
                  {steeringOptions[id].label}
                  {id === defaults.steering ? tx('tuning', 'essentials.default') : ''}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </Field>
        {form.steering === 'auto' && (
          <NowRow label={tx('tuning', 'steering.autoUses')}>{autoText(steeringInUse('auto', line), line)}</NowRow>
        )}
        <Field
          id="priority"
          label={tx('tuning', 'steering.priority.label')}
          {...explain(
            form.priority === 'wifi'
              ? tx('tuning', 'steering.priority.wifiHint')
              : tx('tuning', 'steering.priority.ethernetHint'),
            [
              'milkflint.steering.priority',
              ...(data.sqm === undefined
                ? []
                : [`sqm.${data.sqm.section}.use_mq`, `sqm.${data.sqm.section}.iqdisc_opts (no-split-gso)`]),
            ],
            <p>
              {tx('tuning', 'steering.priority.why', {
                ethernetQueue: formatBitrate(multiQueueThresholdKbit(false, 'ethernet') * 1000),
                ethernetWhole: formatBitrate(NO_SPLIT_GSO_KBIT.ethernet * 1000),
                wifiQueue: formatBitrate(multiQueueThresholdKbit(false, 'wifi') * 1000),
                wifiWhole: formatBitrate(NO_SPLIT_GSO_KBIT.wifi * 1000),
                pppoeQueue: formatBitrate(MULTI_QUEUE_PPPOE_KBIT * 1000),
              })}
            </p>,
          )}
        >
          <Select
            value={form.priority}
            onValueChange={(v) => {
              set('priority', priorityOf(v));
            }}
          >
            <SelectTrigger id="priority">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {priorities.map((p) => (
                <SelectItem key={p} value={p}>
                  {priorityLabel(p)}
                  {p === defaults.priority ? tx('tuning', 'essentials.default') : ''}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </Field>
        {queue !== undefined && (
          <Field
            id="followQueue"
            label={queue ? tx('tuning', 'steering.queue.on.label') : tx('tuning', 'steering.queue.off.label')}
            {...explain(queue ? tx('tuning', 'steering.queue.on.text') : tx('tuning', 'steering.queue.off.text'), [
              `sqm.${data.sqm?.section ?? '<queue>'}.use_mq`,
              'milkflint.cake.multi_queue',
            ])}
          >
            <Switch
              id="followQueue"
              checked={form.followQueue}
              onCheckedChange={(v) => {
                set('followQueue', v);
              }}
            />
          </Field>
        )}
      </CardContent>
    </Card>
  );
}

export function OffloadCard({
  form,
  data,
  status,
  set,
  onRestart,
}: {
  form: TuningForm;
  data: TuningData;
  status: TuningStatus | undefined;
  set: SetForm;
  /** Restart to apply pending Wi-Fi module options. */
  onRestart: () => void;
}): ReactElement {
  // an older router has no WED status, and so no setting to offer
  const wed = status?.wed;
  const pending = wedNeedsRestart(data.form.wed, wed);
  const loadedTokens = status?.knobs.wifi_indexed_tokens;
  // An attached WED owns the pool. A pending WED transition already has
  // its own notice, and the saved token preference travels with it.
  const tokensPending =
    !data.form.wed && wed?.active !== true && typeof loadedTokens === 'boolean' && loadedTokens !== data.form.indexedTokens;
  return (
    <Card>
      <CardHeading title={tx('tuning', 'now.offload')} description={tx('tuning', 'offload.description')} />
      <CardContent>
        {data.firewall === undefined ? (
          <p className="py-3.5 text-sm text-muted-foreground">
            {tx('tuning', 'essentials.theFirewallHasNoDefaultsSectionTo')}{' '}
            <a href="/cgi-bin/luci/admin/network/firewall" className="font-medium link">
              {tx('tuning', 'essentials.lookAtItInLuCI')}
            </a>
            .
          </p>
        ) : (
          <div className="divide-y">
            <Field
              id="offload"
              label={tx('tuning', 'offload.software.label')}
              {...explain(
                tx('tuning', 'essentials.onceAConnectionIsEstablishedItsPackets', {
                  value:
                    !form.offload && (data.form.wed || data.firewall.hardware)
                      ? tx('tuning', 'essentials.hardwareOffloadingWhichNeedsItIsTurned')
                      : '',
                }),
                ['firewall.@defaults[0].flow_offloading', 'firewall.@defaults[0].flow_offloading_hw'],
              )}
            >
              <Switch
                id="offload"
                checked={form.offload}
                onCheckedChange={(v) => {
                  set('offload', v);
                  if (!v) set('wed', false);
                }}
              />
            </Field>
            <Field
              id="wed"
              label={tx('tuning', 'offload.wed.label')}
              {...(data.accessPoint
                ? { status: tx('tuning', 'offload.wed.accessPoint') }
                : {
                    ...explain(tx('tuning', 'offload.wed.text'), ['milkflint.wifi.wed']),
                    ...(data.extraPasswords ? { status: tx('tuning', 'offload.wed.extraPasswords') } : {}),
                  })}
            >
              <div className="flex flex-wrap items-center gap-3">
                <Switch
                  id="wed"
                  checked={form.wed}
                  disabled={data.accessPoint || ((wed === undefined || data.extraPasswords) && !form.wed)}
                  onCheckedChange={(v) => {
                    set('wed', v);
                    if (v) set('offload', true);
                  }}
                />
                <Badge variant="outline">{tx('tuning', 'offload.wed.offByDefault')}</Badge>
              </div>
            </Field>
            {wed !== undefined && (data.form.wed || wed.loaded === true) && (
              <NowRow label={tx('tuning', 'offload.wed.inUse')}>{wedNow(data.form.wed, wed)}</NowRow>
            )}
            {!data.form.wed && data.firewall.hardware && (
              <p className="py-3.5 text-sm text-muted-foreground">
                {tx('tuning', 'essentials.hardwareOffloadingWithoutWEDIsOnIn')}{' '}
                <Link {...pageLink('firewall')} className="font-medium link">
                  {tx('tuning', 'essentials.firewall')}
                </Link>
                {tx('tuning', 'essentials.wiredConnectionsAreForwardedInHardwarePast')}
              </p>
            )}
          </div>
        )}
        {(pending || tokensPending) && (
          <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 py-3.5">
            <Note tone="warning" icon={<RotateCwIcon />} className="min-w-0 flex-1">
              {pending && (data.form.wed ? tx('tuning', 'offload.wed.pendingOn') : tx('tuning', 'offload.wed.pendingOff'))}
              {tokensPending && tx('tuning', 'essentials.theWiFiDriverAppliesTheIndexed')}
            </Note>
            <Button size="sm" variant="outline" onClick={onRestart}>
              {tx('tuning', 'offload.wed.restart')}
            </Button>
          </div>
        )}
      </CardContent>
    </Card>
  );
}
