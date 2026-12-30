import { listFormat } from '@/i18n/intl';
import { T, tx } from '@/i18n';
// The SSH tab: the router's SSH servers (Dropbear's instances), each with
// LuCI's SSH Access settings, plus a server added or removed as LuCI's "Add
// instance" does. Saved through UCI; Dropbear restarts its listener on its
// own, and sessions already open stay.
import { InfoIcon, PlusIcon, Trash2Icon, TriangleAlertIcon } from 'lucide-react';
import { useQuery } from '@tanstack/react-query';
import { type ReactElement, useMemo } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Field } from '@/components/field';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { GoLink } from '@/components/page-kit';
import { SaveBar } from '@/components/save-bar';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import type { Change } from '@/lib/api/uci';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { tabLink } from '@/lib/router';
import { accessQueries } from '../queries';
import type { SshState } from './api';
import { preferredCurves, signsIn } from './keys';
import { lockoutError, newServer, portError, serverChanges, serversOf, type SshServer, sshServersSchema } from './model';

// Protocol names and configuration keys are literal, including in the translated help.
const technical = {
  rootPasswordAuth: 'RootPasswordAuth',
  directInterface: 'DirectInterface',
  interface: 'Interface',
  gatewayPorts: 'GatewayPorts',
  sshV: 'ssh -v',
  mlkem768x25519: 'mlkem768x25519',
  sntrup761x25519: 'sntrup761x25519',
  kexAlgorithm: 'kex: algorithm:',
} as const;

// Radix's Select won't take '' as a value
const EVERY = '*';

function ServerCard({
  n,
  server,
  portProblem,
  networks,
  lockout,
  onChange,
  onRemove,
}: {
  n: number | undefined;
  server: SshServer;
  portProblem: string | undefined;
  networks: readonly string[];
  lockout: string | undefined;
  onChange: (s: SshServer) => void;
  onRemove: () => void;
}): ReactElement {
  const at = `ssh-${String(n ?? 1)}`;
  const set = <K extends keyof SshServer>(key: K, value: SshServer[K]): void => {
    onChange({ ...server, [key]: value });
  };
  // a network named in the config that's gone stays a choice, so the page shows what's set
  const choices = server.network === '' || networks.includes(server.network) ? networks : [...networks, server.network];
  const unusual = [
    !server.rootPasswords && tx('admin-password', 'serversTab.rootNeedsAKey'),
    server.direct && tx('admin-password', 'serversTab.boundToTheNetwork'),
    server.gatewayPorts && tx('admin-password', 'serversTab.gatewayPortsOn'),
  ].filter((x) => x !== false);
  return (
    <Card>
      <CardHeading
        title={
          n === undefined
            ? tx('admin-password', 'serversTab.sSHServer')
            : tx('admin-password', 'serversTab.sSHServer2', { n: String(n) })
        }
        description={tx('admin-password', 'serversTab.dropbearProvidesACommandLineOnThe')}
        action={
          <Switch
            checked={server.enabled}
            aria-label={tx('admin-password', 'serversTab.on', {
              value:
                n === undefined
                  ? tx('admin-password', 'serversTab.sSHServer')
                  : tx('admin-password', 'serversTab.sSHServer2', { n: String(n) }),
            })}
            onCheckedChange={(v) => {
              set('enabled', v);
            }}
          />
        }
      />
      <CardContent className="flex flex-col">
        <div className="divide-y border-t">
          <Field
            id={`${at}-port`}
            label={tx('admin-password', 'model.port')}
            hint={tx('admin-password', 'serversTab.22IsSSHsUsualOne')}
            error={portProblem}
          >
            <Input
              id={`${at}-port`}
              inputMode="numeric"
              className="w-28 tabular"
              value={server.port}
              aria-invalid={portProblem !== undefined}
              aria-describedby={portProblem === undefined ? undefined : `${at}-port-error`}
              onChange={(e) => {
                set('port', e.target.value.trim());
              }}
            />
          </Field>
          <Field
            id={`${at}-network`}
            label={tx('admin-password', 'serversTab.answersOn')}
            hint={tx('admin-password', 'serversTab.theFirewallStillDecidesWhetherTheInternet')}
          >
            <Select
              value={server.network === '' ? EVERY : server.network}
              onValueChange={(v) => {
                onChange({ ...server, network: v === EVERY ? '' : v, direct: v === EVERY ? false : server.direct });
              }}
            >
              <SelectTrigger id={`${at}-network`} className="w-full max-w-64">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={EVERY}>{tx('admin-password', 'serversTab.everyNetwork')}</SelectItem>
                {choices.map((name) => (
                  <SelectItem key={name} value={name}>
                    {name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </Field>
          <Field
            id={`${at}-passwords`}
            label={tx('admin-password', 'serversTab.passwordLogins')}
            hint={tx('admin-password', 'serversTab.turnThisOffToRequireAnSSH')}
            error={lockout}
          >
            <Switch
              id={`${at}-passwords`}
              checked={server.passwords}
              onCheckedChange={(v) => {
                set('passwords', v);
              }}
            />
          </Field>
        </div>
        <MoreSettings summary={unusual.length > 0 ? unusual.join(', ') : tx('admin-password', 'serversTab.asOpenWrtSetsThem')}>
          <Field
            id={`${at}-root`}
            label={tx('admin-password', 'serversTab.rootWithAPassword')}
            hint={tx('admin-password', 'serversTab.theRoutersOnlyAccountIsRootTurning')}
            why={
              <>
                {tx('admin-password', 'serversTab.dropbears')} <span className="font-mono">{technical.rootPasswordAuth}</span>{' '}
                {tx('admin-password', 'serversTab.option')}
              </>
            }
          >
            <Switch
              id={`${at}-root`}
              checked={server.rootPasswords}
              disabled={!server.passwords}
              onCheckedChange={(v) => {
                set('rootPasswords', v);
              }}
            />
          </Field>
          <Field
            id={`${at}-direct`}
            label={tx('admin-password', 'serversTab.boundToTheNetwork2')}
            hint={tx('admin-password', 'serversTab.listensOnTheNetworksDeviceItselfNot')}
            why={
              <>
                {tx('admin-password', 'serversTab.dropbears')} <span className="font-mono">{technical.directInterface}</span>{' '}
                {tx('admin-password', 'serversTab.optionInPlaceOf')} <span className="font-mono">{technical.interface}</span>
                {tx('admin-password', 'serversTab.whichListensOnUpTo10Of')}
              </>
            }
          >
            <Switch
              id={`${at}-direct`}
              checked={server.direct}
              disabled={server.network === ''}
              onCheckedChange={(v) => {
                set('direct', v);
              }}
            />
          </Field>
          <Field
            id={`${at}-gateway`}
            label={tx('admin-password', 'serversTab.gatewayPorts')}
            hint={tx('admin-password', 'serversTab.portsYouForwardOverSSHSshR')}
            why={
              <>
                {tx('admin-password', 'serversTab.dropbears')} <span className="font-mono">{technical.gatewayPorts}</span>{' '}
                {tx('admin-password', 'serversTab.option')}
              </>
            }
          >
            <Switch
              id={`${at}-gateway`}
              checked={server.gatewayPorts}
              onCheckedChange={(v) => {
                set('gatewayPorts', v);
              }}
            />
          </Field>
        </MoreSettings>
        <div className="flex justify-end border-t pt-3">
          <Button variant="ghost" size="sm" onClick={onRemove}>
            <Trash2Icon /> {tx('admin-password', 'serversTab.removeThisServer')}
          </Button>
        </div>
      </CardContent>
    </Card>
  );
}

/** What protects the connection, and what's needed on the computer for it. */
function PostQuantumCard(): ReactElement {
  return (
    <Card>
      <CardHeading title={tx('admin-password', 'serversTab.sessionEncryption')} />
      <CardContent className="flex flex-col gap-3 text-sm">
        <p>{tx('admin-password', 'serversTab.yourSignInKeyProvesWhoYou')}</p>
        <p className="text-muted-foreground">
          <T
            ns="admin-password"
            k="serversTab.checkConnection"
            values={{
              command: <code>{technical.sshV}</code>,
              first: <code>{technical.mlkem768x25519}</code>,
              second: <code>{technical.sntrup761x25519}</code>,
              line: <code>{technical.kexAlgorithm}</code>,
            }}
          />
        </p>
      </CardContent>
    </Card>
  );
}

export function ServersTab({
  data,
  busy,
  onSave,
}: {
  data: SshState;
  busy: boolean;
  onSave: (changes: Change[]) => void;
}): ReactElement {
  const interfaces = useQuery(accessQueries.interfaces());
  const networks = (interfaces.data ?? []).map((i) => i.interface).filter((n) => n !== 'loopback');
  const keys = data.parsedKeys.filter(signsIn).length;
  const choices = listFormat({ type: 'disjunction' }).format(preferredCurves(data.curves).map((c) => `P-${c}`));
  const review = data.parsedKeys.filter((k) => k.note !== undefined);
  const warning = review.some((k) => k.fit !== 'review');
  const schema = useMemo(() => sshServersSchema(keys, data.portsTaken), [keys, data.portsTaken]);
  const saved = useMemo(() => ({ servers: serversOf(data.sections) }), [data.sections]);
  const settings = useSettingsForm({
    schema,
    saved,
    onSave: (values) => {
      onSave(serverChanges(data.sections, values.servers));
    },
  });
  const { form } = settings;
  const { servers } = useFormValues(form);
  // the checks as they stand: a lockout or a bad port keeps Save off
  const lockout = lockoutError(servers, keys);
  const invalid = lockout !== undefined || servers.some((s) => portError(s, servers, data.portsTaken) !== undefined);
  const setServers = (next: SshServer[]): void => {
    form.setFieldValue('servers', next);
  };
  const edit = (i: number, s: SshServer): void => {
    setServers(servers.map((x, j) => (j === i ? s : x)));
  };

  return (
    <>
      <div className="grid items-start gap-4 xl:grid-cols-[minmax(0,1fr)_22rem]">
        <div className="flex flex-col gap-4">
          {servers.length === 0 && (
            <Note tone="warning" icon={<TriangleAlertIcon />} title={tx('admin-password', 'serversTab.noSSHServer')}>
              {tx('admin-password', 'serversTab.nothingAnswersSSHOnTheRouterAdd')}
            </Note>
          )}
          {servers.map((s, i) => (
            <ServerCard
              // a new one has no section yet: its place stands in
              key={s.section ?? `new-${String(i)}`}
              n={servers.length > 1 ? i + 1 : undefined}
              server={s}
              portProblem={portError(s, servers, data.portsTaken)}
              networks={networks}
              lockout={s.enabled && (!s.passwords || !s.rootPasswords) ? lockout : undefined}
              onChange={(next) => {
                edit(i, next);
              }}
              onRemove={() => {
                setServers(servers.filter((_, j) => j !== i));
              }}
            />
          ))}
          <Button
            variant="outline"
            className="w-fit"
            onClick={() => {
              setServers([...servers, newServer(servers, data.portsTaken)]);
            }}
          >
            <PlusIcon /> {tx('admin-password', 'serversTab.addAnSSHServer')}
          </Button>
          {servers.length > 0 && !servers.some((s) => s.enabled) && (
            <Note tone="info" icon={<InfoIcon />}>
              {tx('admin-password', 'serversTab.everySSHServerIsOffNothingAnswers')}
            </Note>
          )}
        </div>
        <div className="flex flex-col gap-4">
          {(review.length > 0 || keys === 0) && (
            <Note
              tone={warning ? 'warning' : 'info'}
              icon={warning ? <TriangleAlertIcon /> : <InfoIcon />}
              title={
                review.length === 0
                  ? tx('admin-password', 'serversTab.signInWithAKey')
                  : review.length === 1
                    ? tx('admin-password', 'serversTab.1SSHKeyToReview')
                    : tx('admin-password', 'serversTab.sSHKeysToReview', { length: review.length })
              }
            >
              {warning && tx('admin-password', 'serversTab.checkKeyStrengthAndCompatibilityBeforeTurning')}
              {choices !== ''
                ? tx('admin-password', 'serversTab.forANewKeyThisRouterSupports', { choices })
                : tx('admin-password', 'serversTab.chooseAKeyTypeThisRouterAccepts')}{' '}
              <GoLink to={tabLink('admin-password', 'ssh-keys', 'password')} className="inline-flex">
                {review.length > 0 ? tx('admin-password', 'serversTab.reviewSSHKeys') : tx('admin-password', 'makeKey.makeAKey')}
              </GoLink>
            </Note>
          )}
          <PostQuantumCard />
        </div>
      </div>
      <SaveBar visible={settings.dirty} busy={busy} invalid={invalid} onSave={settings.save} onRevert={settings.discard} />
    </>
  );
}
