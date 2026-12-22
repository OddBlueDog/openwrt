import { ArrowDownIcon, ArrowUpIcon, CableIcon, PlusIcon, RefreshCwIcon } from 'lucide-react';
import { useMutation, useQueryClient, useSuspenseQuery } from '@tanstack/react-query';
import { type ReactElement, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { PageHeader } from '@/components/layout/page-header';
import { PageBoundary } from '@/components/page-boundary';
import { Answer, AnswerCell, Figure, GoLink, ChoiceCards } from '@/components/page-kit';
import { SaveArea } from '@/components/save-area';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { APPLY_SCOPE, type ApplyState } from '@/hooks/use-apply';
import { useSettingsForm, useFormValues } from '@/lib/form/use-settings-form';
import { liveQuery, settingsQuery } from '@/lib/query/options';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import { errorMessage } from '@/lib/utils';
import { SwitchRow } from '../firewall/parts';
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
        title="Multi-WAN"
        description="Keep a backup internet connection ready or share new connections across several links."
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
        <CardHeading title="Multi-WAN isn’t installed" status="This page needs a MilkFlint build with mwan3." />
      </Card>
    );
  if (customConfig(data))
    return (
      <Card>
        <CardHeading
          title="Custom Multi-WAN configuration"
          status="Existing mwan3 rules are managed outside MilkFlint. They have been left intact."
        />
        <CardContent>
          <a className="link" href="/cgi-bin/luci/admin/network">
            Open LuCI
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
          aria-label={'Move ' + name + (n < 0 ? ' up' : ' down')}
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
  if (h?.tracking === 'down') return <Badge variant="destructive">Monitor stopped</Badge>;
  if (h?.running === true && h.status === 'online') return <Badge variant="success">Online</Badge>;
  if (h?.status === 'offline' || h?.up === false) return <Badge variant="destructive">Offline</Badge>;
  return <Badge variant="outline">{h?.tracking === 'paused' ? 'Paused' : 'Checking'}</Badge>;
}
function Editor({ config }: { config: Config }): ReactElement {
  const saved = useMemo(() => readPlan(config), [config]);
  const choices = useMemo(() => candidates(config), [config]);
  const live = useLive({ ...liveQuery(['multi-wan', 'health'], readHealth, 5000), enabled: saved.enabled });
  const client = useQueryClient();
  const [editing, setEditing] = useState<Editing>();
  const mutation = useMutation({
    scope: APPLY_SCOPE,
    mutationFn: (plan: Plan) => applyPlan(plan, config),
    onSuccess: async () => {
      await client.invalidateQueries();
    },
  });
  const state: ApplyState = mutation.isPending
    ? { phase: 'applying' }
    : mutation.isError
      ? { phase: 'failed', message: errorMessage(mutation.error) }
      : mutation.isSuccess
        ? { phase: 'done', nothingChanged: false }
        : { phase: 'idle' };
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
        ? 'Unplug the modem from ' + label(l) + ' before saving. This port will rejoin your home network.'
        : label(l) + ' will stay outside the LAN. Check its bridge and VLAN settings before reusing it.',
    ),
    ...joining.map(
      (l) => 'Set up from Wi-Fi or another port. Connect the modem to ' + label(l) + ' only after this page confirms the change.',
    ),
  ];
  const linkLabel = (name: string, ls: WanLine[]): string => {
    const l = ls.find((x) => x.name === name);
    return l ? label(l) : name;
  };
  const first = links[0];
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
      <ApplyStatus state={state} />
      <Answer columns={3} label="Internet links now">
        <AnswerCell
          title="Multi-WAN"
          value={<Badge variant={saved.enabled ? 'success' : 'outline'}>{saved.enabled ? 'On' : 'Off'}</Badge>}
          action={<GoLink to={pageLink('internet')}>Primary internet settings</GoLink>}
        >
          {saved.enabled ? 'Checking reachability through each link.' : 'Normal routing is in use.'}
        </AnswerCell>
        <AnswerCell
          title={saved.enabled ? 'Online now' : 'Links ready'}
          value={
            <Figure>
              {saved.enabled ? (active ? String(online) + ' / ' + String(saved.links.length) : '—') : saved.links.length}
            </Figure>
          }
          action={
            saved.enabled && (
              <Button size="sm" variant="ghost" onClick={live.refresh}>
                <RefreshCwIcon />
                Refresh
              </Button>
            )
          }
        >
          {live.error !== undefined
            ? 'Link status is unavailable.'
            : saved.enabled
              ? 'Updated every 5 seconds.'
              : 'Add another provider or a backup modem below.'}
        </AnswerCell>
        <AnswerCell
          title="New connections"
          value={
            <Figure>
              {saved.enabled
                ? { backup: 'Failover', balance: 'Balanced', custom: 'Priority groups' }[saved.strategy]
                : 'Default route'}
            </Figure>
          }
        >
          {shares.length > 0
            ? shares.map((s) => linkLabel(s.interface, saved.links) + ' ' + String(Math.round(s.percent)) + '%').join(' · ')
            : 'Existing connections may need to reconnect after a failure.'}
        </AnswerCell>
      </Answer>
      {active && !activated(saved, active) && (
        <p role="alert" className="rounded-lg bg-warning-subtle p-3 text-sm text-warning-foreground">
          Some routing rules or link monitors are missing. Check mwan3 in <GoLink to={pageLink('startup')}>Startup</GoLink> and
          the system log.
        </p>
      )}
      <Card>
        <CardHeading
          title="Internet links"
          status={plan.enabled ? 'Choose how to use each connection.' : 'Configure your links before switching on.'}
          action={
            <SwitchRow
              id="multi-wan"
              title="Enable Multi-WAN"
              checked={plan.enabled}
              onChange={(on) => {
                form.setFieldValue('enabled', on);
              }}
            />
          }
        />
        <CardContent className="flex flex-col gap-4">
          <ChoiceCards
            label="Routing strategy"
            columns={3}
            value={plan.strategy}
            onChange={(v) => {
              form.setFieldValue('strategy', v);
            }}
            options={[
              {
                value: 'backup',
                label: 'Failover',
                hint: 'Use the first healthy link. New connections return to it when it recovers.',
              },
              { value: 'balance', label: 'Balance', hint: 'Split new connections by weight. A single transfer uses one link.' },
              { value: 'custom', label: 'Priority groups', hint: 'Balance links at the same priority. Lower numbers go first.' },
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
                      {plan.strategy === 'backup'
                        ? tier === 1
                          ? 'Primary'
                          : 'Backup ' + String(tier - 1)
                        : total > 0
                          ? String(Math.round((100 * Number(l.weight)) / total)) + '% of group'
                          : 'Check weight'}{' '}
                      · Checks every {l.interval} s · {l.down} misses to fail over
                    </p>
                    {h && (
                      <details className="text-xs text-muted-foreground">
                        <summary className="cursor-pointer py-1">Ping results</summary>
                        {h.track_ip.map((t) => (
                          <p key={t.ip} className="font-mono wrap-anywhere">
                            {t.ip} · {t.status}
                            {t.latency !== null && t.latency !== undefined && t.latency > 0
                              ? ' · ' + String(t.latency) + ' ms'
                              : ''}
                            {t.packetloss !== null && t.packetloss !== undefined && (t.packetloss > 0 || (t.latency ?? 0) > 0)
                              ? ' · ' + String(t.packetloss) + '% loss'
                              : ''}
                          </p>
                        ))}
                      </details>
                    )}
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    {plan.strategy === 'custom' && number('tier', 'Priority')}
                    {plan.strategy !== 'backup' && number('weight', 'Weight')}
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
                      aria-label={'Edit ' + label(l)}
                      onClick={() => {
                        setEditing({ kind: 'link', index: i, value: l });
                      }}
                    >
                      Edit
                    </Button>
                  </div>
                </div>
              );
            })}
          </div>
          <div className="flex flex-wrap items-center gap-3">
            <Button variant="outline" size="sm" onClick={addLink} disabled={available.length === 0}>
              <PlusIcon />
              Add link
            </Button>
            <p className="max-w-prose text-xs text-muted-foreground">
              {available.length > 0
                ? 'Use a spare LAN port or an existing interface in the WAN firewall zone.'
                : 'No unused links. Configure another WAN interface in LuCI, then refresh this page.'}
            </p>
          </div>
          {plan.enabled && (
            <p className="text-sm text-muted-foreground">
              Each address family routes independently.{' '}
              {links.every((l) => l.family === 'ipv4')
                ? 'IPv6 stays on its usual route, and stops while that line is down. '
                : 'Devices keep the IPv6 addresses their first line gave them, and another provider usually refuses those: count on IPv4 for failover. '}
              Smart Queue settings stay on their original interfaces. VPN routing takes priority over these rules. If you use{' '}
              <GoLink to={pageLink('banip')}>banIP</GoLink>, check all uplinks under Advanced. Automatic detection can miss a
              backup link.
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
          title="Traffic rules"
          status="The first match wins. All other connections follow the strategy above."
          action={
            <Button variant="outline" size="sm" onClick={addRule} disabled={links.length === 0}>
              <PlusIcon />
              Add rule
            </Button>
          }
        />
        <CardContent className="divide-y">
          {rules.length === 0 && (
            <p className="text-sm text-muted-foreground">
              For example, keep a work laptop on one provider by matching its reserved address.
            </p>
          )}
          {rules.map((r, i) => (
            <div className="flex flex-wrap items-center justify-between gap-2 py-3" key={i}>
              <div className="min-w-0 text-sm wrap-anywhere">
                <p className="font-medium">
                  {i + 1}. {r.source !== '' ? r.source : 'Any device'} → {r.destination !== '' ? r.destination : 'Anywhere'}{' '}
                  {r.proto === 'all' ? '' : r.proto.toUpperCase() + ' ' + r.port}
                </p>
                <p className="text-muted-foreground">
                  {r.fallback ? 'Prefer' : 'Only'} {linkLabel(r.link, links)} · {r.family === 'ipv4' ? 'IPv4' : 'IPv6'}
                  {r.sticky ? ' · Sticky sessions' : ''}
                </p>
              </div>
              <div className="flex items-center gap-1">
                <Arrows
                  index={i}
                  total={rules.length}
                  name={'rule ' + String(i + 1)}
                  onMove={(delta) => {
                    setRules(move(rules, i, delta));
                  }}
                />
                <Button
                  variant="outline"
                  size="sm"
                  aria-label={'Edit rule ' + String(i + 1)}
                  onClick={() => {
                    setEditing({ kind: 'rule', index: i, value: r });
                  }}
                >
                  Edit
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
        warningTitle="Ethernet ports will change"
        confirm={
          warnings.length > 0
            ? {
                title: 'Change Ethernet port roles?',
                description:
                  warnings.join(' ') + ' If this page loses contact, the router will undo unconfirmed settings after 60 seconds.',
                action: 'Apply changes',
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
