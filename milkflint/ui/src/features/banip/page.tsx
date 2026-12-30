import { tx } from '@/i18n/core';
// Security → banIP: blocking addresses known for attacks (banIP's feeds),
// countries and networks, and your own allowlist and blocklist, at the
// router's firewall. The status at the top (with its lookup and the day of
// drops), then Protection (how much to block), Lists (your own) and
// Activity (what's been blocked); everything else in the Advanced sheet.
// banIP does the work (its own nftables table); the router side is
// source/feed/milkflint-ui/files/features/banip.
import { useQuery } from '@tanstack/react-query';
import { Link, useNavigate } from '@tanstack/react-router';
import { ArrowUpCircleIcon, ChevronRightIcon, InfoIcon, PackageXIcon, SlidersHorizontalIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { PackageUpdatesCard } from '@/components/package-updates';
import { PageHeader } from '@/components/layout/page-header';
import { FormSkeleton, LoadError } from '@/components/page-states';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { TabPanel, Tabs } from '@/components/ui/tabs';
import type { ApplyState } from '@/hooks/use-apply';
import { useLive } from '@/lib/query/use-live';
import { pageLink, tabFrom, tabLink, useSubPath } from '@/lib/router';
import { errorMessage } from '@/lib/utils';
import { ActivityTab } from './activity';
import { AdvancedSheet } from './advanced-sheet';
import { enableBanip, runAction, saveOptions } from './api';
import { banipQueries, useBanipRefresh, useBanipWrite } from './queries';
import { ListsTab } from './lists';
import { ProtectionTab } from './protection';
import { PRESETS, type PresetId } from './feeds';
import { plainFeeds, withPreset } from './model';
import type { Options } from './options';
import { StatusCard } from './status-card';
import { LicenseCard } from './license-card';

type TabId = 'protection' | 'lists' | 'activity';
const TABS: { id: TabId; label: string }[] = [
  {
    id: 'protection',
    get label(): string {
      return tx('banip', 'page.tab.protection');
    },
  },
  {
    id: 'lists',
    get label(): string {
      return tx('banip', 'page.tab.lists');
    },
  },
  {
    id: 'activity',
    get label(): string {
      return tx('banip', 'page.tab.activity');
    },
  },
];

export function BanipPage(): ReactElement {
  const status = useLive(banipQueries.status());
  const config = useQuery(banipQueries.config());
  const write = useBanipWrite();
  const reload = useBanipRefresh();
  // the tab is in the address (#/banip/activity), so a link or the menu's search opens it
  const tab = tabFrom(useSubPath(), TABS, 'protection');
  const navigate = useNavigate();
  const setTab = (t: TabId): void => {
    void navigate(tabLink('banip', t, 'protection'));
  };
  const [advanced, setAdvanced] = useState(false);
  const [busy, setBusy] = useState<string>();
  const [state, setState] = useState<ApplyState>({ phase: 'idle' });
  // the preset card picked under Protection and not saved yet: turning banIP on starts it
  const [pick, setPick] = useState<PresetId>();
  const s = status.data;
  const c = config.data;

  // a write refreshes every banIP read once it went through (useBanipWrite)
  const run = (what: string, fn: () => Promise<unknown>, note?: string): void => {
    setBusy(what);
    setState({ phase: 'applying' });
    write.mutateAsync(fn).then(
      () => {
        setBusy(undefined);
        setState({ phase: 'done', nothingChanged: false, note });
      },
      (err: unknown) => {
        setBusy(undefined);
        setState({ phase: 'failed', message: errorMessage(err) });
        status.refresh();
      },
    );
  };

  const header = (
    <PageHeader
      title="banIP"
      description={tx('banip', 'page.description')}
      actions={
        c?.installed === true && c.mode !== 'ap' ? (
          <Button
            variant="outline"
            size="sm"
            onClick={() => {
              setAdvanced(true);
            }}
          >
            <SlidersHorizontalIcon /> {tx('banip', 'page.advanced')}
          </Button>
        ) : undefined
      }
    />
  );
  if (s === undefined || c === undefined) {
    const err = status.error ?? config.error ?? undefined;
    return (
      <>
        {header}
        {err !== undefined && !status.loading && !config.isLoading ? (
          <LoadError
            error={err}
            retry={() => {
              status.refresh();
              void config.refetch();
            }}
          />
        ) : (
          <FormSkeleton />
        )}
      </>
    );
  }
  if (!s.installed || !c.installed) {
    return (
      <>
        {header}
        <Alert>
          <PackageXIcon />
          <AlertTitle>{tx('banip', 'page.missing.title')}</AlertTitle>
          <AlertDescription>
            <p>{tx('banip', 'page.missing.body')}</p>
            <Button size="sm" variant="outline" className="mt-2" asChild>
              <Link {...pageLink('upgrade')}>
                <ArrowUpCircleIcon /> {tx('banip', 'page.missing.upgrade')}
              </Link>
            </Button>
          </AlertDescription>
        </Alert>
      </>
    );
  }

  // the settings as saved: when they change (a save), the tabs' drafts start again from them
  const version = JSON.stringify([c.options, c.milkflint, c.custom, (c.catalogue ?? []).map((f) => f.name)]);

  // nothing chosen yet: turning it on starts the recommended lists, rather than nothing
  const empty = plainFeeds(c.options ?? {}).length === 0 && (c.options?.['ban_feed'] ?? []).length === 0;
  const toggle = (on: boolean): void => {
    if (!on) {
      run('toggle', () => enableBanip(false), tx('banip', 'page.applied.off'));
      return;
    }
    // a preset card picked under Protection and not saved yet wins; with nothing chosen at all, Recommended
    const want = pick === 'recommended' || pick === 'strict' ? pick : empty ? 'recommended' : undefined;
    const title = PRESETS.find((p) => p.id === want)?.title;
    run(
      'toggle',
      async () => {
        if (want !== undefined) {
          const o = withPreset(c.options ?? {}, want);
          const lists: Options = {};
          for (const k of ['ban_feed', 'ban_feedin', 'ban_feedout', 'ban_feedinout', 'ban_feedreset'] as const) {
            const v = o[k];
            if (v !== undefined) lists[k] = v;
          }
          await saveOptions(lists, { preset: want });
        }
        await enableBanip(true);
      },
      title !== undefined ? tx('banip', 'page.banIPIsOnWithTheListsIts', { title }) : tx('banip', 'page.applied.on'),
    );
  };

  return (
    <>
      {header}
      <div className="flex flex-col gap-4">
        <ApplyStatus state={state} />
        {c.mode === 'ap' && (
          <Alert variant="info">
            <InfoIcon />
            <AlertTitle>{tx('banip', 'page.ap.title')}</AlertTitle>
            <AlertDescription>
              <p>{tx('banip', 'page.ap.body')}</p>
              <Link
                {...pageLink('mode')}
                className="mt-1 inline-flex w-fit items-center gap-0.5 font-medium link underline-offset-4"
              >
                {tx('banip', 'page.ap.mode')}
                <ChevronRightIcon className="size-4" />
              </Link>
            </AlertDescription>
          </Alert>
        )}
        <StatusCard
          s={s}
          busy={busy}
          conntrack={c.tools?.conntrack === true}
          nothingChosen={empty}
          onToggle={toggle}
          onUpdate={() => {
            run('update', () => runAction('reload'), tx('banip', 'page.applied.updating'));
          }}
          onRestart={() => {
            run('restart', () => runAction('restart'), tx('banip', 'page.applied.restarting'));
          }}
          onChanged={() => {
            status.refresh();
          }}
        />
        {c.mode !== 'ap' && (
          <>
            <Tabs label="banIP" prefix="banip" items={TABS} value={tab} onChange={setTab} className="mt-2" />
            {/* Protection and Your lists stay mounted, so unsaved edits survive a look at another tab; Activity polls, so only while it's shown */}
            <TabPanel prefix="banip" id="protection" value={tab}>
              <ProtectionTab key={version} c={c} s={s} onSaved={reload} onPick={setPick} />
            </TabPanel>
            <TabPanel prefix="banip" id="lists" value={tab}>
              <ListsTab key={version} c={c} />
            </TabPanel>
            <TabPanel prefix="banip" id="activity" value={tab}>
              {tab === 'activity' && <ActivityTab c={c} s={s} onSaved={reload} />}
            </TabPanel>
          </>
        )}
        <PackageUpdatesCard
          name="banip"
          title={tx('banip', 'protection.updates.title')}
          notes={tx('banip', 'page.notes')}
          backNote={tx('banip', 'page.backNote')}
          onInstalled={reload}
        />
        <LicenseCard s={s} />
      </div>
      {advanced && (
        <AdvancedSheet
          c={c}
          onClose={() => {
            setAdvanced(false);
          }}
          onChanged={reload}
          onSave={(changes: Options) => {
            setAdvanced(false);
            run(
              'advanced',
              () => saveOptions(changes),
              c.enabled === true ? tx('banip', 'page.applied.savedRestarts') : tx('banip', 'page.applied.saved'),
            );
          }}
        />
      )}
    </>
  );
}
