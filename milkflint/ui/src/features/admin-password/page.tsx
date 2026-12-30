import { listFormat } from '@/i18n/intl';
import { tx } from '@/i18n/core';
// Router access: who can sign in to these pages, LuCI and SSH, and how;
// LuCI's Administration pages in one (Router Password, SSH Access, SSH-Keys,
// HTTP(S) Access, Repository Public Keys). It opens on the answer: is a
// password set, is HTTPS on, what SSH takes. Each part is a tab in the
// address (#/admin-password/ssh-keys); the route stays #/admin-password,
// which the password reminder links to, and #/https lands on its tab.
import { useQuery } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { type ReactElement, useEffect, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { PageHeader } from '@/components/layout/page-header';
import { Answer, AnswerCell, GoLink } from '@/components/page-kit';
import { LoadError } from '@/components/page-states';
import { SaveBar } from '@/components/save-bar';
import { Badge } from '@/components/ui/badge';
import { Skeleton } from '@/components/ui/skeleton';
import { TabPanel, Tabs } from '@/components/ui/tabs';
import { type ApplyState, useApply } from '@/hooks/use-apply';
import { type PageLink, tabFrom, tabLink, useSubPath } from '@/lib/router';
import { type AdminPassword, useSession } from '@/lib/session';
import { CertificateCard, HttpsCard, Moved } from '../https/section';
import { httpsAnswer, useHttps } from '../https/use-https';
import { PackageKeysTab } from './package-keys/tab';
import { PasswordCard } from './password-card';
import { accessQueries } from './queries';
import type { SshState } from './ssh/api';
import { signsIn } from './ssh/keys';
import { KeysTab } from './ssh/keys-tab';
import { canSignInWithPassword, serversOf } from './ssh/model';
import { ServersTab } from './ssh/servers-tab';

type Tab = 'password' | 'https' | 'ssh' | 'ssh-keys' | 'package-keys';

const TABS: readonly { id: Tab; label: string }[] = [
  {
    id: 'password',
    get label(): string {
      return tx('admin-password', 'page.password');
    },
  },
  { id: 'https', label: 'HTTPS' },
  { id: 'ssh', label: 'SSH' },
  {
    id: 'ssh-keys',
    get label(): string {
      return tx('admin-password', 'page.sSHKeys');
    },
  },
  {
    id: 'package-keys',
    get label(): string {
      return tx('admin-password', 'page.packageKeys');
    },
  },
];

const tabTo = (tab: Tab): PageLink => tabLink('admin-password', tab, 'password');

/** What SSH does with the password, as saved: undefined until it's read. */
interface SshAnswer {
  on: boolean;
  passwords: boolean;
  keys: number;
  ports: string[];
}

function sshAnswerOf(data: SshState | undefined): SshAnswer | undefined {
  if (data === undefined) return undefined;
  const on = serversOf(data.sections).filter((s) => s.enabled);
  return {
    on: on.length > 0,
    passwords: canSignInWithPassword(on),
    keys: data.parsedKeys.filter(signsIn).length,
    ports: on.map((s) => s.port),
  };
}

/** Where the password is asked for. */
function whereOf(ssh: SshAnswer | undefined): string {
  return ssh !== undefined && (!ssh.on || !ssh.passwords)
    ? tx('admin-password', 'page.hereAndInLuCI')
    : tx('admin-password', 'page.hereInLuCIAndOverSSH');
}

function passwordAnswer(
  password: AdminPassword,
  ssh: SshAnswer | undefined,
): { badge: ReactElement; text: string; next: string } {
  const where = whereOf(ssh);
  switch (password) {
    case 'set':
      return {
        badge: <Badge variant="success">{tx('admin-password', 'answer.set.badge')}</Badge>,
        text: tx('admin-password', 'page.signingInNeedsIt', {
          where,
          value: ssh?.on === true && ssh.passwords ? tx('admin-password', 'page.anSSHKeySignsInWithoutIt') : '',
        }),
        next: tx('admin-password', 'answer.set.next'),
      };
    case 'none':
      return {
        badge: <Badge variant="warning">{tx('admin-password', 'answer.none.badge')}</Badge>,
        text: tx('admin-password', 'page.anyoneOnYourNetworkCanSignIn', { where }),
        next: tx('admin-password', 'answer.none.next'),
      };
    case 'old-default':
      return {
        badge: <Badge variant="warning">{tx('admin-password', 'answer.oldDefault.badge')}</Badge>,
        text: tx('admin-password', 'page.itsTheOldDefaultPasswordSoAnyone', { where }),
        next: tx('admin-password', 'answer.set.next'),
      };
  }
}

function SshCell({ ssh, failed }: { ssh: SshAnswer | undefined; failed: boolean }): ReactElement {
  if (ssh === undefined) {
    return (
      <AnswerCell
        title="SSH"
        value={
          failed ? (
            <Badge variant="destructive">{tx('admin-password', 'summary.https.failed.badge')}</Badge>
          ) : (
            <Skeleton className="h-6 w-24 rounded-full" />
          )
        }
      >
        {failed ? tx('admin-password', 'page.theRouterDidntSayHowSSHIs') : undefined}
      </AnswerCell>
    );
  }
  const badge = !ssh.on ? (
    <Badge variant="secondary">{tx('admin-password', 'page.off')}</Badge>
  ) : !ssh.passwords && ssh.keys === 0 ? (
    <Badge variant="warning">{tx('admin-password', 'page.checkYourKeys')}</Badge>
  ) : !ssh.passwords ? (
    <Badge variant="success">{tx('admin-password', 'page.keysOnly')}</Badge>
  ) : ssh.keys > 0 ? (
    <Badge variant="success">{tx('admin-password', 'page.keysAndPassword')}</Badge>
  ) : (
    <Badge variant="info">{tx('admin-password', 'page.passwordOnly')}</Badge>
  );
  return (
    <AnswerCell
      title="SSH"
      value={badge}
      action={
        <GoLink to={tabTo(ssh.keys === 0 ? 'ssh-keys' : 'ssh')}>
          {ssh.keys === 0 ? tx('admin-password', 'page.addAKey') : tx('admin-password', 'page.sSHSettings')}
        </GoLink>
      }
    >
      {ssh.on
        ? tx('admin-password', 'page.onPort', {
            value: listFormat().format(ssh.ports),
            value2:
              ssh.keys === 0
                ? tx('admin-password', 'page.noConfirmedSignInKeys')
                : tx('admin-password', 'page.countPluralOneOtherOfASupported', { count: ssh.keys }),
          })
        : tx('admin-password', 'page.nothingAnswersSSH')}
    </AnswerCell>
  );
}

export function RouterAccessPage(): ReactElement {
  const navigate = useNavigate();
  const session = useSession();
  const password: AdminPassword = session.status === 'authenticated' ? session.adminPassword : 'set';
  const sub = useSubPath();
  const tab = tabFrom(sub, TABS, 'password');
  const h = useHttps();
  const sshQuery = useQuery(accessQueries.ssh());
  // On phones the summary grows as its answers arrive. Jump to the form once it settles.
  const summaryLoading = h.loading || sshQuery.isPending;
  useEffect(() => {
    if (sub === 'password' && !summaryLoading) document.getElementById('pw-new')?.scrollIntoView({ block: 'center' });
  }, [sub, summaryLoading]);
  const { refetch: refetchSsh } = sshQuery;
  const ssh = {
    data: sshQuery.data,
    error: sshQuery.error ?? undefined,
    reload: () => {
      void refetchSsh();
    },
  };
  // a save reads SSH's settings again (useApply refreshes every query)
  const sshApply = useApply();
  const [status, setStatus] = useState<ApplyState>({ phase: 'idle' });
  // one toast: the last thing saved here
  const [last, setLast] = useState<'https' | 'ssh' | 'other'>('other');
  const report = (s: ApplyState): void => {
    setLast('other');
    setStatus(s);
  };

  const sshAnswer = sshAnswerOf(ssh.data);
  const pa = passwordAnswer(password, sshAnswer);
  const ha = httpsAnswer(h);
  const httpsFailed = h.error !== undefined && h.data === undefined;
  const sshFailed = ssh.error !== undefined && ssh.data === undefined;
  const sshPanel = (body: (data: SshState) => ReactElement): ReactElement =>
    sshFailed ? (
      <LoadError error={ssh.error} retry={ssh.reload} />
    ) : ssh.data === undefined ? (
      <Skeleton className="h-64 rounded-xl" />
    ) : (
      body(ssh.data)
    );

  return (
    <>
      <PageHeader
        title={tx('admin-password', 'header.title')}
        description={tx('admin-password', 'page.whoCanSignInToThesePages')}
      />
      <div className="flex flex-col gap-4">
        {h.state.phase === 'moved' ? (
          <Moved url={h.state.url} fingerprint={h.fingerprint} />
        ) : (
          <ApplyStatus state={last === 'https' ? h.state : last === 'ssh' ? sshApply.state : status} />
        )}
        <Answer columns={3} label={tx('admin-password', 'page.routerAccessNow')}>
          <AnswerCell
            title={tx('admin-password', 'summary.signIn.title')}
            value={pa.badge}
            action={<GoLink to={tabTo('password')}>{pa.next}</GoLink>}
          >
            {pa.text}
          </AnswerCell>
          {httpsFailed ? (
            <AnswerCell
              title={tx('admin-password', 'summary.https.title')}
              value={<Badge variant="destructive">{tx('admin-password', 'summary.https.failed.badge')}</Badge>}
            >
              {tx('admin-password', 'page.theRouterDidntSayWhatItsWeb')}
            </AnswerCell>
          ) : h.data === undefined ? (
            <AnswerCell
              title={tx('admin-password', 'summary.https.title')}
              value={<Skeleton className="h-6 w-20 rounded-full" />}
            />
          ) : (
            <AnswerCell
              title={tx('admin-password', 'summary.https.title')}
              value={ha.badge}
              action={
                ha.next ??
                (h.form === undefined ? undefined : (
                  <GoLink to={tabTo('https')}>{tx('admin-password', 'summary.https.jump')}</GoLink>
                ))
              }
            >
              {ha.text}
            </AnswerCell>
          )}
          <SshCell ssh={sshAnswer} failed={sshFailed} />
        </Answer>
        <Tabs
          label={tx('admin-password', 'header.title')}
          prefix="ra"
          items={TABS}
          value={tab}
          onChange={(t) => {
            void navigate(tabTo(t));
          }}
          className="mt-2"
        />
        {/* every tab stays mounted, so unsaved edits survive a look at another tab */}
        <TabPanel prefix="ra" id="password" value={tab} className="max-w-2xl">
          <PasswordCard password={password} where={whereOf(sshAnswer)} onResult={report} />
        </TabPanel>
        <TabPanel prefix="ra" id="https" value={tab} className="flex flex-col gap-4">
          {httpsFailed ? (
            <LoadError error={h.error} retry={h.reload} />
          ) : (
            <div className="grid items-start gap-4 xl:grid-cols-2">
              <HttpsCard h={h} id="https-settings" />
              <CertificateCard h={h} />
            </div>
          )}
          <SaveBar
            // once moved, this page's calls go to the other protocol: nothing more to save here
            visible={h.dirty && h.state.phase !== 'moved'}
            busy={h.state.phase === 'applying'}
            invalid={false}
            onSave={() => {
              setLast('https');
              h.save();
            }}
            onRevert={h.revert}
          />
        </TabPanel>
        <TabPanel prefix="ra" id="ssh" value={tab}>
          {sshPanel((data) => (
            <ServersTab
              data={data}
              busy={sshApply.state.phase === 'applying'}
              onSave={(changes) => {
                setLast('ssh');
                void sshApply.apply(changes);
              }}
            />
          ))}
        </TabPanel>
        <TabPanel prefix="ra" id="ssh-keys" value={tab}>
          {sshPanel((data) => (
            <KeysTab data={data} onStatus={report} />
          ))}
        </TabPanel>
        <TabPanel prefix="ra" id="package-keys" value={tab}>
          <PackageKeysTab onStatus={report} />
        </TabPanel>
      </div>
    </>
  );
}
