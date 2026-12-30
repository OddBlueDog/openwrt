import { tx } from '@/i18n/core';
// The Firewall page: OpenWrt's firewall (fw4) as traffic rules and zones,
// covering what LuCI's firewall pages do apart from port forwards, which
// have a page of their own. It opens on the answer (what the internet can
// reach, whose rules there are), from the live config. Everything is read
// and written through UCI, as LuCI does; the hit counts come from the
// running ruleset and the warnings from fw4's own check. The tab is in the
// URL (#/firewall/zones), so links and the back button land on it; the old
// #/firewall/forwards goes to the Port forwards page.
import { useSuspenseQuery } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { ArrowUpDownIcon, CheckIcon, PlusIcon, SearchIcon, ShieldBanIcon, XIcon } from 'lucide-react';
import { type ReactElement, useEffect, useRef, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { PageHeader } from '@/components/layout/page-header';
import { PageBoundary } from '@/components/page-boundary';
import { useLive } from '@/lib/query/use-live';
import { pageLink, tabFrom, tabLink, useSubPath } from '@/lib/router';
import { FirewallAnswer } from './answer';
import { FirewallDialogs } from './dialogs';
import { firewallQueries } from './queries';
import { type RuleMode, RulesTable } from './rules-table';
import { useFirewallActions } from './use-actions';
import { CheckWarnings } from './warnings';
import { ZonesTab } from './zones';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { TabPanel, Tabs } from '@/components/ui/tabs';

type Tab = 'rules' | 'zones';

const tabs = [{ id: 'rules' }, { id: 'zones' }] as const;

export function FirewallPage(): ReactElement {
  const sub = useSubPath();
  const tab = tabFrom(sub, tabs, 'rules');
  const navigate = useNavigate();
  const goTo = (t: Tab): void => {
    void navigate(tabLink('firewall', t, 'rules'));
  };
  // port forwards were a tab here: old links and bookmarks land on their page
  useEffect(() => {
    if (sub === 'forwards') void navigate({ ...pageLink('port-forwards'), replace: true });
  }, [sub, navigate]);
  return (
    <PageBoundary>
      <Firewall tab={tab} goTo={goTo} />
    </PageBoundary>
  );
}

// a save refreshes every read (useApply): nothing more to do here
const noop = (): void => undefined;

function Firewall({ tab, goTo }: { tab: Tab; goTo: (t: Tab) => void }): ReactElement {
  const { data } = useSuspenseQuery(firewallQueries.config());
  const counters = useLive(firewallQueries.counters());
  const mappings = useLive(firewallQueries.upnpMappings());
  const warnings = useLive(firewallQueries.warnings());
  const { state, actions, dialog, setDialog, save, submit, applyNow } = useFirewallActions(noop);

  const [mode, setMode] = useState<RuleMode>('all');
  const [search, setSearch] = useState('');
  const reordering = mode === 'reorder';
  const reviewing = mode === 'router' || mode === 'devices';
  const review = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (tab === 'rules' && reviewing) review.current?.focus();
  }, [reviewing, tab]);

  return (
    <>
      <PageHeader
        title={tx('firewall', 'header.title')}
        description={tx('firewall', 'header.description')}
        actions={
          tab === 'rules' ? (
            <>
              <Button variant="outline" disabled={actions.applying} onClick={actions.blockDevice}>
                <ShieldBanIcon /> {tx('firewall', 'rules.blockDevice')}
              </Button>
              <Button
                disabled={actions.applying}
                onClick={() => {
                  actions.editRule(undefined);
                }}
              >
                <PlusIcon /> {tx('firewall', 'rules.add')}
              </Button>
            </>
          ) : undefined
        }
      />
      <div className="@container flex flex-col gap-4">
        <ApplyStatus state={state} />
        <CheckWarnings warnings={warnings.data} />
        <FirewallAnswer
          data={data}
          upnp={mappings.data?.length ?? 0}
          onReview={(target) => {
            setSearch('');
            setMode(target);
            if (tab !== 'rules') goTo('rules');
            else review.current?.focus();
          }}
        />
        <div className="flex flex-wrap items-end justify-between gap-x-4 gap-y-3 @2xl:border-b">
          <Tabs
            label={tx('firewall', 'header.title')}
            prefix="fw"
            items={[
              {
                id: 'rules',
                label: (
                  <span className="flex items-center gap-2">
                    {tx('firewall', 'tabs.rules')}{' '}
                    <span aria-hidden className="rounded-md bg-muted px-1.5 py-0.5 text-xs text-muted-foreground tabular">
                      {data.cfg.rules.length}
                    </span>
                  </span>
                ),
              },
              { id: 'zones', label: tx('firewall', 'tabs.zones') },
            ]}
            value={tab}
            onChange={goTo}
            className="items-end pt-2 @2xl:w-auto @2xl:border-b-0"
          />
          {tab === 'rules' && (
            <div className="flex w-full flex-wrap items-center gap-2 @2xl:w-auto @2xl:pb-2.5">
              {reviewing && (
                <Button
                  ref={review}
                  variant="secondary"
                  size="sm"
                  onClick={() => {
                    setSearch('');
                    setMode('all');
                  }}
                >
                  {tx('firewall', 'rules.all')} <XIcon />
                </Button>
              )}
              <div className="relative min-w-32 flex-1 @2xl:w-52 @2xl:flex-none">
                <SearchIcon className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground" />
                <Input
                  type="search"
                  className="pl-9"
                  aria-label={tx('firewall', 'rules.search')}
                  placeholder={tx('firewall', 'rules.search')}
                  value={search}
                  disabled={reordering}
                  onChange={(event) => {
                    setSearch(event.target.value);
                  }}
                />
              </div>
              {!reviewing && (
                <Button
                  variant={reordering ? 'default' : 'outline'}
                  aria-pressed={reordering}
                  disabled={actions.applying || (!reordering && (search.trim() !== '' || data.cfg.rules.length < 2))}
                  onClick={() => {
                    setMode(reordering ? 'all' : 'reorder');
                  }}
                >
                  {reordering ? (
                    <>
                      <CheckIcon /> {tx('firewall', 'rules.done')}
                    </>
                  ) : (
                    <>
                      <ArrowUpDownIcon /> {tx('firewall', 'rules.reorder')}
                    </>
                  )}
                </Button>
              )}
            </div>
          )}
        </div>
        {/* every tab stays mounted, so unsaved zone edits survive a look at another tab */}
        <TabPanel prefix="fw" id="rules" value={tab}>
          <RulesTable data={data} counters={counters.data} actions={actions} mode={mode} search={search} />
        </TabPanel>
        <TabPanel prefix="fw" id="zones" value={tab}>
          <ZonesTab data={data} counters={counters.data} actions={actions} onSubmit={applyNow} />
        </TabPanel>
        <FirewallDialogs
          dialog={dialog}
          data={data}
          confirm={actions.confirm}
          onClose={() => {
            setDialog(undefined);
          }}
          onSave={save}
          onSubmit={submit}
        />
      </div>
    </>
  );
}
