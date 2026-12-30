import { tx } from '@/i18n/core';
import { carryOn } from '@/i18n/intl';
import { T } from '@/i18n/react';
import { ArrowDownIcon, ArrowUpIcon, CableIcon, PlusIcon, RefreshCwIcon, TriangleAlertIcon } from 'lucide-react';
import { useMutation, useQueryClient, useSuspenseQuery } from '@tanstack/react-query';
import { type ReactElement, useMemo, useState } from 'react';
import { MutationApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { PageHeader } from '@/components/layout/page-header';
import { PageBoundary } from '@/components/page-boundary';
import { Answer, AnswerCell, Figure, GoLink, ChoiceCards } from '@/components/page-kit';
import { SaveArea } from '@/components/save-area';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { APPLY_SCOPE, refreshAfterApply } from '@/hooks/use-apply';
import { useSettingsForm, useFormValues } from '@/lib/form/use-settings-form';
import { liveQuery, settingsQuery } from '@/lib/query/options';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import { getSessionId } from '@/lib/ubus';
import { SwitchRow } from '../firewall/parts';
import { BACKUP_LINKS } from '../usb-internet/backup';
import { UsbBackupCard } from '../usb-internet/backup-card';
import { activated, applyPlan, loadConfig, readHealth, type Health } from './api';
import { LinkEditor, RuleEditor } from './editors';
import {
  label,
  candidates,
  canReturn,
  customConfig,
  planError,
  priority,
  readPlan,
  schema,
  type Config,
  type Plan,
  type WanLine,
  type WanRule,
} from './model';

export function MultiWanPage(): ReactElement {
  return (
    <>
      <PageHeader
        title={tx('multi-wan', 'page.multiWAN')}
        description={tx('multi-wan', 'page.keepABackupInternetConnectionReadyOr')}
      />
      <PageBoundary>
        <Settings />
      </PageBoundary>
    </>
  );
}

function Settings(): ReactElement {
  const { data } = useSuspenseQuery(settingsQuery(['multi-wan', 'config'], loadConfig));
  if (!data)
    return (
      <Card>
        <CardHeading title={tx('multi-wan', 'page.multiWANIsntInstalled')} status={tx('multi-wan', 'page.statusThisPageNeeds')} />
      </Card>
    );
  if (customConfig(data))
    return (
      <Card>
        <CardHeading
          title={tx('multi-wan', 'page.customMultiWANConfiguration')}
          status={tx('multi-wan', 'page.statusExistingMwanRules')}
        />
        <CardContent>
          <a className="link" href="/cgi-bin/luci/admin/network">
            {tx('multi-wan', 'page.openLuCI')}
          </a>
        </CardContent>
      </Card>
    );
  return <Editor config={data} />;
}

type Editing = { kind: 'link'; index: number; value: WanLine } | { kind: 'rule'; index: number; value: WanRule };
function move<T>(items: T[], i: number, delta: number): T[] {
  const next = items.slice();
  const item = next.splice(i, 1)[0];
  if (item !== undefined) next.splice(i + delta, 0, item);
  return next;
}
function Arrows({
  index,
  total,
  name,
  onMove,
}: {
  index: number;
  total: number;
  name: string;
  onMove: (delta: number) => void;
}): ReactElement | null {
  if (total < 2) return null;
  return (
    <>
      {[-1, 1].map((n) => (
        <Button
          key={n}
          variant="ghost"
          size="icon"
          aria-label={tx('multi-wan', n < 0 ? 'page.moveUp' : 'page.moveDown', { name })}
          disabled={index + n < 0 || index + n >= total}
          onClick={() => {
            onMove(n);
          }}
        >
          {n < 0 ? <ArrowUpIcon /> : <ArrowDownIcon />}
        </Button>
      ))}
    </>
  );
}
function healthBadge(h: Health | undefined): ReactElement {
  if (h?.tracking === 'down') return <Badge variant="destructive">{tx('multi-wan', 'page.monitorStopped')}</Badge>;
  if (h?.running === true && h.status === 'online') return <Badge variant="success">{tx('multi-wan', 'page.online')}</Badge>;
  if (h?.status === 'offline' || h?.up === false) return <Badge variant="destructive">{tx('multi-wan', 'page.offline')}</Badge>;
  return (
    <Badge variant="outline">
      {h?.tracking === 'paused' ? tx('multi-wan', 'page.paused') : tx('multi-wan', 'page.checking')}
    </Badge>
  );
}
function Editor({ config }: { config: Config }): ReactElement {
  const saved = useMemo(() => readPlan(config), [config]);
  const choices = useMemo(() => candidates(config), [config]);
  const live = useLive({ ...liveQuery(['multi-wan', 'health'], () => readHealth(), 5000), enabled: saved.enabled });
  const client = useQueryClient();
  const [session] = useState(getSessionId);
  const [editing, setEditing] = useState<Editing>();
  const mutation = useMutation({
    scope: APPLY_SCOPE,
    mutationFn: (plan: Plan) => applyPlan(plan, config, session),
    onSuccess: () => refreshAfterApply(client),
  });
  const settings = useSettingsForm({
    saved,
    schema: useMemo(() => schema(config), [config]),
    onSave: async (p) => {
      try {
        await mutation.mutateAsync(p);
        return { phase: 'done' };
      } catch {
        return { phase: 'failed' };
      }
    },
  });
  const { form } = settings;
  const plan = useFormValues(form);
  const { links, rules } = plan;
  const setLinks = (ls: WanLine[]) => {
    form.setFieldValue('links', ls);
  };
  const setRules = (rs: WanRule[]) => {
    form.setFieldValue('rules', rs);
  };
  // A second IPv4 line is the usual first setup. Keep the existing
  // secondary WANs ahead of ports which would leave the LAN.
  const available = choices
    .filter((c) => !links.some((l) => l.name === c.name))
    .sort((a, b) => Number(b.family === links[0]?.family) - Number(a.family === links[0]?.family));
  const issue = planError(plan, config);
  const online = saved.links.filter(
    (l) => live.data?.interfaces[l.name]?.running === true && live.data.interfaces[l.name]?.status === 'online',
  ).length;
  const active = saved.enabled && live.error === undefined ? live.data : undefined;
  const shares = active ? [...(active.policies.ipv4['mf_ipv4'] ?? []), ...(active.policies.ipv6['mf_ipv6'] ?? [])] : [];
  const before = saved.enabled ? saved.links.filter((l) => l.port.length > 0) : [];
  const after = plan.enabled ? links.filter((l) => l.port.length > 0) : [];
  const leaving = before.filter((l) => !after.some((x) => x.port === l.port));
  const joining = after.filter((l) => !before.some((x) => x.port === l.port));
  const warnings = [
    ...leaving.map((l) =>
      canReturn(config, l.port)
        ? tx('multi-wan', 'page.unplugTheModemFrom') + label(l) + tx('multi-wan', 'page.beforeSavingThisPortWillRejoinYour')
        : label(l) + tx('multi-wan', 'page.willStayOutsideTheLANCheckIts'),
    ),
    ...joining.map(
      (l) =>
        tx('multi-wan', 'page.setUpFromWiFiOrAnother') + label(l) + tx('multi-wan', 'page.onlyAfterThisPageConfirmsTheChange'),
    ),
  ];
  const linkLabel = (name: string, ls: WanLine[]): string => {
    const l = ls.find((x) => x.name === name);
    return l ? label(l) : name;
  };
  const first = links[0];
  const backupInUse = saved.links.some((l) => BACKUP_LINKS.includes(l.name));
  const close = () => {
    setEditing(undefined);
  };
  const addLink = () => {
    if (available[0]) setEditing({ kind: 'link', index: links.length, value: available[0] });
  };
  const addRule = () => {
    if (first)
      setEditing({
        kind: 'rule',
        index: rules.length,
        value: {
          source: '',
          destination: '',
          port: '',
          link: first.name,
          family: first.family,
          proto: 'all',
          fallback: true,
          sticky: false,
        },
      });
  };
  return (
    <div className="flex flex-col gap-4">
      <MutationApplyStatus mutation={mutation} />
      <Answer columns={3} label={tx('multi-wan', 'page.internetLinksNow')}>
        <AnswerCell
          title={tx('multi-wan', 'page.multiWAN')}
          value={
            <Badge variant={saved.enabled ? 'success' : 'outline'}>
              {saved.enabled ? tx('multi-wan', 'page.on') : tx('multi-wan', 'page.off')}
            </Badge>
          }
          action={<GoLink to={pageLink('internet')}>{tx('multi-wan', 'page.primaryInternetSettings')}</GoLink>}
        >
          {saved.enabled
            ? tx('multi-wan', 'page.checkingReachabilityThroughEachLink')
            : tx('multi-wan', 'page.normalRoutingIsInUse')}
        </AnswerCell>
        <AnswerCell
          title={saved.enabled ? tx('multi-wan', 'page.onlineNow') : tx('multi-wan', 'page.linksReady')}
          value={
            <Figure>
              {saved.enabled ? (active ? String(online) + ' / ' + String(saved.links.length) : '—') : saved.links.length}
            </Figure>
          }
          action={
            saved.enabled && (
              <Button size="sm" variant="ghost" onClick={live.refresh}>
                <RefreshCwIcon />
                {tx('multi-wan', 'page.refresh')}
              </Button>
            )
          }
        >
          {live.error !== undefined
            ? tx('multi-wan', 'page.linkStatusIsUnavailable')
            : saved.enabled
              ? tx('multi-wan', 'page.updatedEvery5Seconds')
              : tx('multi-wan', 'page.addAnotherProviderOrABackupModem')}
        </AnswerCell>
        <AnswerCell
          title={tx('multi-wan', 'page.newConnections')}
          value={
            <Figure>
              {saved.enabled
                ? {
                    backup: tx('multi-wan', 'page.failover'),
                    balance: tx('multi-wan', 'page.balanced'),
                    custom: tx('multi-wan', 'page.priorityGroups'),
                  }[saved.strategy]
                : tx('multi-wan', 'page.defaultRoute')}
            </Figure>
          }
        >
          {shares.length > 0
            ? shares.map((s) => linkLabel(s.interface, saved.links) + ' ' + String(Math.round(s.percent)) + '%').join(' · ')
            : tx('multi-wan', 'page.existingConnectionsMayNeedToReconnectAfter')}
        </AnswerCell>
      </Answer>
      {active && !activated(saved, active) && (
        <Alert variant="warning" role="alert">
          <TriangleAlertIcon />
          <AlertDescription>
            <p>
              {tx('multi-wan', 'page.someRoutingRulesOrLinkMonitorsAre')}{' '}
              <GoLink to={pageLink('startup')}>{tx('multi-wan', 'page.startup')}</GoLink>
              {carryOn(tx('multi-wan', 'page.andTheSystemLog'))}
            </p>
          </AlertDescription>
        </Alert>
      )}
      <PageBoundary>
        <UsbBackupCard inUse={backupInUse} active={saved.enabled && backupInUse} />
      </PageBoundary>
      <Card>
        <CardHeading
          title={tx('multi-wan', 'page.internetLinks')}
          status={
            plan.enabled
              ? tx('multi-wan', 'page.chooseHowToUseEachConnection')
              : tx('multi-wan', 'page.configureYourLinksBeforeSwitchingOn')
          }
          action={
            <SwitchRow
              id="multi-wan"
              title={tx('multi-wan', 'page.enableMultiWAN')}
              checked={plan.enabled}
              onChange={(on) => {
                form.setFieldValue('enabled', on);
              }}
            />
          }
        />
        <CardContent className="flex flex-col gap-4">
          <ChoiceCards
            label={tx('multi-wan', 'page.routingStrategy')}
            columns={3}
            value={plan.strategy}
            onChange={(v) => {
              form.setFieldValue('strategy', v);
            }}
            options={[
              {
                value: 'backup',
                label: tx('multi-wan', 'page.failover'),
                hint: tx('multi-wan', 'page.useTheFirstHealthyLinkNewConnections'),
              },
              {
                value: 'balance',
                label: tx('multi-wan', 'page.balance'),
                hint: tx('multi-wan', 'page.splitNewConnectionsByWeightASingle'),
              },
              {
                value: 'custom',
                label: tx('multi-wan', 'page.priorityGroups'),
                hint: tx('multi-wan', 'page.balanceLinksAtTheSamePriorityLower'),
              },
            ]}
          />
          <div className="divide-y border-y">
            {links.map((l, i) => {
              const h = active?.interfaces[l.name];
              const tier = priority(plan, l);
              const group = links.filter((x) => x.family === l.family && priority(plan, x) === tier);
              const total = group.reduce((sum, x) => sum + Number(x.weight), 0);
              const number = (k: 'weight' | 'tier', text: string) => (
                <label className="flex items-center gap-2 text-xs">
                  {text}
                  <Input
                    aria-label={label(l) + ' ' + text}
                    inputMode="numeric"
                    className="w-16 tabular"
                    value={l[k]}
                    onChange={(e) => {
                      setLinks(links.map((x) => (x === l ? { ...l, [k]: e.target.value } : x)));
                    }}
                  />
                </label>
              );
              return (
                <div key={l.name} className="flex flex-wrap items-center justify-between gap-3 py-4">
                  <div className="min-w-0 grow space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <CableIcon className="size-4 text-muted-foreground" />
                      <h3 className="font-semibold">{label(l)}</h3>
                      <Badge variant="secondary">{l.family === 'ipv4' ? 'IPv4' : 'IPv6'}</Badge>
                      {saved.enabled && saved.links.some((x) => x.name === l.name) && live.error === undefined && healthBadge(h)}
                    </div>
                    <p className="text-sm text-muted-foreground">
                      <T
                        ns="multi-wan"
                        k="page.checksEverySMissesToFailOver"
                        values={{
                          value:
                            plan.strategy === 'backup'
                              ? tier === 1
                                ? tx('multi-wan', 'page.primary')
                                : tx('multi-wan', 'page.backup') + String(tier - 1)
                              : total > 0
                                ? String(Math.round((100 * Number(l.weight)) / total)) + tx('multi-wan', 'page.ofGroup')
                                : tx('multi-wan', 'page.checkWeight'),
                          interval: l.interval,
                          down: l.down,
                        }}
                      />
                    </p>
                    {h && (
                      <details className="text-xs text-muted-foreground">
                        <summary className="cursor-pointer py-1">{tx('multi-wan', 'page.pingResults')}</summary>
                        {h.track_ip.map((t) => (
                          <p key={t.ip} className="font-mono wrap-anywhere">
                            {t.ip} · {t.status}
                            {t.latency !== null && t.latency !== undefined && t.latency > 0
                              ? ' · ' + String(t.latency) + ' ms'
                              : ''}
                            {t.packetloss !== null && t.packetloss !== undefined && (t.packetloss > 0 || (t.latency ?? 0) > 0)
                              ? ' · ' + String(t.packetloss) + tx('multi-wan', 'page.loss')
                              : ''}
                          </p>
                        ))}
                      </details>
                    )}
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    {plan.strategy === 'custom' && number('tier', tx('multi-wan', 'page.priority'))}
                    {plan.strategy !== 'backup' && number('weight', tx('multi-wan', 'page.weight'))}
                    {plan.strategy === 'backup' && (
                      <Arrows
                        name={label(l)}
                        index={i}
                        total={links.length}
                        onMove={(delta) => {
                          setLinks(move(links, i, delta));
                        }}
                      />
                    )}
                    <Button
                      size="sm"
                      variant="outline"
                      aria-label={tx('multi-wan', 'editors.edit') + label(l)}
                      onClick={() => {
                        setEditing({ kind: 'link', index: i, value: l });
                      }}
                    >
                      {tx('multi-wan', 'editors.edit')}
                    </Button>
                  </div>
                </div>
              );
            })}
          </div>
          <div className="flex flex-wrap items-center gap-3">
            <Button variant="outline" size="sm" onClick={addLink} disabled={available.length === 0}>
              <PlusIcon />
              {tx('multi-wan', 'page.addLink')}
            </Button>
            <p className="max-w-prose text-xs text-muted-foreground">
              {available.length > 0
                ? tx('multi-wan', 'page.useASpareLANPortOrAn')
                : tx('multi-wan', 'page.noUnusedLinksConfigureAnotherWANInterface')}
            </p>
          </div>
          {plan.enabled && (
            <p className="text-sm text-muted-foreground">
              {tx('multi-wan', 'page.eachAddressFamilyRoutesIndependently')}{' '}
              {links.every((l) => l.family === 'ipv4')
                ? tx('multi-wan', 'page.iPv6StaysOnItsUsualRouteAnd')
                : tx('multi-wan', 'page.devicesKeepTheIPv6AddressesTheirFirst')}
              {tx('multi-wan', 'page.smartQueueSettingsStayOnTheirOriginal')} <GoLink to={pageLink('banip')}>banIP</GoLink>
              {tx('multi-wan', 'page.checkAllUplinksUnderAdvancedAutomaticDetection')}
            </p>
          )}
          {issue !== undefined && (
            <p role="alert" className="text-sm text-destructive">
              {issue}
            </p>
          )}
        </CardContent>
      </Card>
      <Card>
        <CardHeading
          title={tx('multi-wan', 'page.trafficRules')}
          status={tx('multi-wan', 'page.statusTheFirstMatch')}
          action={
            <Button variant="outline" size="sm" onClick={addRule} disabled={links.length === 0}>
              <PlusIcon />
              {tx('multi-wan', 'page.addRule')}
            </Button>
          }
        />
        <CardContent className="divide-y">
          {rules.length === 0 && (
            <p className="text-sm text-muted-foreground">{tx('multi-wan', 'page.forExampleKeepAWorkLaptopOn')}</p>
          )}
          {rules.map((r, i) => (
            <div className="flex flex-wrap items-center justify-between gap-2 py-3" key={i}>
              <div className="min-w-0 text-sm wrap-anywhere">
                <p className="font-medium">
                  {i + 1}. {r.source !== '' ? r.source : tx('multi-wan', 'editors.anyDevice')} →{' '}
                  {r.destination !== '' ? r.destination : tx('multi-wan', 'editors.anywhere')}{' '}
                  {r.proto === 'all' ? '' : r.proto.toUpperCase() + ' ' + r.port}
                </p>
                <p className="text-muted-foreground">
                  {r.fallback ? tx('multi-wan', 'page.prefer') : tx('multi-wan', 'page.only')} {linkLabel(r.link, links)} ·{' '}
                  {r.family === 'ipv4' ? 'IPv4' : 'IPv6'}
                  {r.sticky ? tx('multi-wan', 'page.stickySessions') : ''}
                </p>
              </div>
              <div className="flex items-center gap-1">
                <Arrows
                  index={i}
                  total={rules.length}
                  name={tx('multi-wan', 'page.ruleNumber', { number: i + 1 })}
                  onMove={(delta) => {
                    setRules(move(rules, i, delta));
                  }}
                />
                <Button
                  variant="outline"
                  size="sm"
                  aria-label={tx('multi-wan', 'page.editRule') + String(i + 1)}
                  onClick={() => {
                    setEditing({ kind: 'rule', index: i, value: r });
                  }}
                >
                  {tx('multi-wan', 'editors.edit')}
                </Button>
              </div>
            </div>
          ))}
        </CardContent>
      </Card>
      <SaveArea
        visible={settings.dirty}
        busy={mutation.isPending}
        invalid={issue !== undefined}
        warnings={warnings}
        warningTitle={tx('multi-wan', 'page.ethernetPortsWillChange')}
        confirm={
          warnings.length > 0
            ? {
                title: tx('multi-wan', 'page.changeEthernetPortRoles'),
                description: warnings.join(' ') + tx('multi-wan', 'page.ifThisPageLosesContactTheRouter'),
                action: tx('multi-wan', 'page.applyChanges'),
              }
            : undefined
        }
        onSave={settings.save}
        onRevert={settings.discard}
      />
      {editing?.kind === 'link' && (
        <LinkEditor
          choices={available}
          initial={editing.value}
          onClose={close}
          {...(editing.index < links.length && {
            onRemove: () => {
              setLinks(links.filter((_, i) => i !== editing.index));
              close();
            },
          })}
          onSave={(l) => {
            const next = links.slice();
            next[editing.index] = l;
            setLinks(next);
            close();
          }}
        />
      )}
      {editing?.kind === 'rule' && (
        <RuleEditor
          links={links}
          initial={editing.value}
          onClose={close}
          {...(editing.index < rules.length && {
            onRemove: () => {
              setRules(rules.filter((_, i) => i !== editing.index));
              close();
            },
          })}
          onSave={(r) => {
            const next = rules.slice();
            next[editing.index] = r;
            setRules(next);
            close();
          }}
        />
      )}
    </div>
  );
}
