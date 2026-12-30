import { tx } from '@/i18n/core';
// A static route in a side sheet: the network, the gateway (empty: on the
// interface itself), the interface it goes out on, and under More settings
// its metric and routing table. What LuCI set that the page doesn't edit is
// said, and kept. The form and its changes are model.ts's; the sheet closes
// once the save went through and keeps the failure on screen when it didn't.
import { InfoIcon, Trash2Icon } from 'lucide-react';
import { type ReactElement, useId, useMemo } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
import { SegmentedField, SelectField, SwitchField, TextField } from '@/components/form';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import type { Change, Section } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import type { InterfaceRow } from '../interfaces/model';
import { type Route, routeChanges, routeForm, routeFormSchema } from './model';

const mainTable = 'main';

const families = [
  { value: 'ipv4', label: 'IPv4' },
  { value: 'ipv6', label: 'IPv6' },
] as const;

export function RouteSheet({
  route,
  interfaces,
  network,
  applying,
  onClose,
  onSubmit,
  onDelete,
}: {
  /** undefined: a new one */
  route: Route | undefined;
  interfaces: readonly InterfaceRow[];
  network: readonly Section[];
  applying: boolean;
  onClose: () => void;
  /** applies the changes; the failure's message when that didn't go through */
  onSubmit: (changes: Change[]) => Promise<string | undefined>;
  /** asks first, then deletes it */
  onDelete: () => void;
}): ReactElement {
  const id = useId();
  const names = useMemo(() => interfaces.map((i) => i.name), [interfaces]);
  const schema = useMemo(() => routeFormSchema(names, network), [names, network]);
  const saved = useMemo(() => routeForm(route, 'ipv4', names.includes('lan') ? 'lan' : (names[0] ?? '')), [route, names]);
  const {
    settings,
    values: f,
    failed,
    submitting,
  } = useSheetForm({ schema, saved, submit: (v) => onSubmit(routeChanges(v, route, network)) });
  const { form } = settings;
  const errors = formErrors(schema, f);
  const v6 = f.family === 'ipv6';
  const more = [
    f.metric === '' ? undefined : tx('static-routes', 'routeSheet.metricValue', { metric: f.metric }),
    f.table === '' ? undefined : tx('static-routes', 'page.tableNumber', { table: f.table }),
  ].filter((x) => x !== undefined);

  return (
    <EditorSheet
      title={route === undefined ? tx('static-routes', 'page.addARoute') : route.target}
      description={tx('static-routes', 'routeSheet.trafficForTheNetworkGoesToThe')}
      onClose={onClose}
      focusSheet={route !== undefined}
      status={
        <>
          {route !== undefined && (
            <Button
              variant="ghost"
              className="-ml-2 text-destructive hover:text-destructive"
              disabled={applying}
              onClick={onDelete}
            >
              <Trash2Icon /> {tx('static-routes', 'routeSheet.delete')}
            </Button>
          )}
          {failed !== undefined && <p className="text-xs font-medium text-destructive">{failed}</p>}
        </>
      }
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('common', 'cancel')}
          </Button>
          <Button disabled={Object.keys(errors).length > 0 || !settings.dirty || submitting || applying} onClick={settings.save}>
            {route === undefined ? tx('static-routes', 'routeSheet.addTheRoute') : tx('common', 'save')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-5 px-6 py-5">
        {route === undefined && (
          <form.Field name="family">
            {(field) => (
              <SegmentedField
                field={field}
                id={`${id}-family`}
                label={tx('static-routes', 'routeSheet.addresses')}
                layout="stacked"
                options={families}
              />
            )}
          </form.Field>
        )}
        <form.Field name="target">
          {(field) => (
            <TextField
              field={field}
              id={`${id}-target`}
              label={tx('static-routes', 'page.network')}
              layout="stacked"
              trim
              className="font-mono"
              showError={f.target !== ''}
              placeholder={v6 ? 'fd00:20::/64' : '10.0.20.0/24'}
              hint={tx('static-routes', 'routeSheet.theAddressesItReachesWithTheirPrefix')}
            />
          )}
        </form.Field>
        <form.Field name="gateway">
          {(field) => (
            <TextField
              field={field}
              id={`${id}-gateway`}
              label={tx('static-routes', 'page.gateway')}
              layout="stacked"
              trim
              className="font-mono"
              placeholder={v6 ? 'fd00::2' : '192.168.1.2'}
              hint={tx('static-routes', 'routeSheet.theRouterThatReachesItEmptyThe')}
            />
          )}
        </form.Field>
        <form.Field name="interface">
          {(field) => (
            <SelectField
              field={field}
              id={`${id}-interface`}
              label={tx('static-routes', 'page.interface')}
              layout="stacked"
              placeholder={tx('static-routes', 'routeSheet.chooseOne')}
              options={interfaces.map((i) => ({
                value: i.name,
                label: (
                  <span>
                    <span className="font-mono">{i.name}</span>
                    {i.label !== undefined && <span className="text-muted-foreground"> · {i.label}</span>}
                  </span>
                ),
              }))}
              hint={tx('static-routes', 'routeSheet.whereItGoesOutTheRouteIs')}
            />
          )}
        </form.Field>
        <form.Field name="enabled">
          {(field) => (
            <SwitchField
              field={field}
              id={`${id}-on`}
              label={tx('static-routes', 'page.on')}
              layout="stacked"
              hint={tx('static-routes', 'routeSheet.offKeepsItHereWithoutAddingIt')}
            />
          )}
        </form.Field>
        <MoreSettings
          layout="stacked"
          summary={more.length === 0 ? undefined : more.join(', ')}
          forceOpen={errors['metric'] !== undefined || errors['table'] !== undefined}
        >
          <form.Field name="metric">
            {(field) => (
              <TextField
                field={field}
                id={`${id}-metric`}
                label={tx('static-routes', 'page.metric')}
                layout="stacked"
                trim
                inputMode="numeric"
                className="tabular"
                placeholder="0"
                hint={tx('static-routes', 'routeSheet.betweenRoutesToTheSameNetworkThe')}
              />
            )}
          </form.Field>
          <form.Field name="table">
            {(field) => (
              <TextField
                field={field}
                id={`${id}-table`}
                label={tx('static-routes', 'routeSheet.routingTable')}
                layout="stacked"
                trim
                className="font-mono"
                placeholder={mainTable}
                hint={tx('static-routes', 'routeSheet.forPolicyRoutingARuleSendsSome')}
              />
            )}
          </form.Field>
        </MoreSettings>
        {route !== undefined && route.others.length > 0 && (
          <Note tone="info" icon={<InfoIcon />} title={tx('static-routes', 'routeSheet.alsoSetInLuCIAndKept')}>
            <span className="font-mono text-xs">{route.others.join(', ')}</span>
          </Note>
        )}
      </div>
    </EditorSheet>
  );
}
