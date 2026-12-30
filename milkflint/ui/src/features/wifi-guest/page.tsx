import { tx } from '@/i18n';
// Guest Wi-Fi: the visitors' front door to the guest networks. Each one is a
// subnet like any other (Subnets & VLANs lists it too, and edits it with the
// same sheet); this page is what a host needs: each guest network on or off,
// its Wi-Fi name, the devices on it now and the QR code to join, and a new
// one made for visitors in a click. Up to three, guest to guest3: Home's
// Guest Wi-Fi card and Device control's switch know them by those names.
// Below them, Other networks: every other subnet with Wi-Fi of its own (set up
// on Subnets & VLANs, for cameras, smart-home devices and the like), with the
// same switch, QR code and Edit, so every Wi-Fi name besides the main one is
// in one place.
import { useSuspenseQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { PlusIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, useCallback, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { PageHeader } from '@/components/layout/page-header';
import { PageBoundary } from '@/components/page-boundary';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { useApply } from '@/hooks/use-apply';
import type { Change } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import type { ExtraId } from '../networks';
import { useWed } from '../tuning/use-wed';
import { WedNotice } from '../tuning/wed-notice';
import { saveChanges, toForm, vlanFormSchema, withoutNetwork } from '../vlans/model';
import { pageHost } from '@/lib/router-url';
import { saveRisks } from '../vlans/risks';
import { vlanQueries } from '../vlans/queries';
import { RemoveDialog } from '../vlans/remove-dialog';
import { SubnetSheet } from '../vlans/subnet-sheet';
import type { Kind } from '../vlans/vnet';
import { isGuestNetwork } from './guest';
import { GuestList } from './overview';
import { guestQueries } from './queries';
import { ConnectedNow } from './side';

export function GuestWifiPage(): ReactElement {
  return (
    <PageBoundary>
      <GuestWifi />
    </PageBoundary>
  );
}

function GuestWifi(): ReactElement {
  const { data } = useSuspenseQuery(vlanQueries.settings());
  const live = useLive(vlanQueries.live()).data;
  // hardware offloading with WED turns the speed limits off; setting one turns WED off
  const wed = useWed();
  const reloadWed = wed.reload;
  const onApplied = useCallback(() => {
    reloadWed();
  }, [reloadWed]);
  const { state, apply } = useApply(onApplied);
  const [open, setOpen] = useState<{ id: ExtraId; added: Kind | undefined }>();
  const [removing, setRemoving] = useState<ExtraId>();
  const nets = data.nets.filter((n) => isGuestNetwork(n.id));
  // the other subnets whose Wi-Fi is set up, on or off: turned off, its access points are kept (disabled), so it stays here
  const others = data.nets.filter((n) => !isGuestNetwork(n.id) && Object.keys(n.aps).length > 0);
  const listed = [...nets, ...others];
  // the devices on every network listed, in one look at the access points
  const guests = useLive({ ...guestQueries.clients(), enabled: listed.length > 0 }).data;
  const form = toForm(data);
  const freeGuest = data.freeGuestIds[0];

  const submit = async (changes: Change[]): Promise<string | undefined> => {
    const end = await apply(changes);
    if (end.phase === 'failed') return end.message;
    setOpen(undefined);
    return undefined;
  };
  const add = (): void => {
    if (freeGuest !== undefined) setOpen({ id: freeGuest, added: 'visitors' });
  };
  // on or off at once, the rest as it is. Its sheet opens instead when the switch alone can't say enough: the
  // save could cut this page off, something there needs fixing first, or its Wi-Fi was never set up (its name
  // and password would be new, and unseen)
  const toggle = (id: ExtraId, on: boolean): void => {
    const next = { ...form, nets: form.nets.map((f) => (f.id === id ? { ...f, wifi: { ...f.wifi, enabled: on } } : f)) };
    const net = data.nets.find((n) => n.id === id);
    const fresh = on && net !== undefined && Object.keys(net.aps).length === 0;
    const invalid = Object.keys(formErrors(vlanFormSchema(data), next)).length > 0;
    const lockouts = saveRisks(next, form, data, { here: pageHost() }).lockouts;
    if (fresh || invalid || lockouts.length > 0) {
      setOpen({ id, added: undefined });
      return;
    }
    void apply(saveChanges(next, form, data));
  };
  const only = listed.length === 1 ? listed[0] : undefined;
  const list = (title: string, description: string, shown: typeof nets, status?: ReactNode): ReactElement => (
    <GuestList
      title={title}
      description={description}
      status={status}
      nets={shown.map((n) => n.form)}
      radios={data.ctx.radios}
      guests={guests}
      busy={state.phase === 'applying'}
      onToggle={toggle}
      onEdit={(id) => {
        setOpen({ id, added: undefined });
      }}
    />
  );

  return (
    <>
      <PageHeader
        title={tx('wifi-guest', 'page.title')}
        description={tx('wifi-guest', 'page.wiFiOfItsOwnForVisitors')}
        actions={
          nets.length > 0 &&
          freeGuest !== undefined && (
            <Button variant="outline" onClick={add}>
              <PlusIcon />
              {tx('wifi-guest', 'add.title')}
            </Button>
          )
        }
      />
      <div className="flex flex-col gap-4">
        {wed.on && listed.length > 0 && (
          <WedNotice title={tx('wifi-guest', 'wed.title')}>
            {tx('wifi-guest', 'page.theRoutersChipForwardsEstablishedConnectionsBy')}
          </WedNotice>
        )}
        <ApplyStatus state={state} />
        {nets.length === 0 ? (
          <Card>
            <CardHeading title={tx('wifi-guest', 'empty.title')} description={tx('wifi-guest', 'page.aWiFiNameOfItsOwn')} />
            <CardContent className="flex flex-col items-start gap-3">
              <Button onClick={add}>
                <PlusIcon />
                {tx('wifi-guest', 'add.title')}
              </Button>
              <p className="text-sm text-muted-foreground">
                {tx('wifi-guest', 'page.forSmartHomeDevicesCamerasOrA')}{' '}
                <Link {...pageLink('subnets')} className="font-medium link">
                  {tx('wifi-guest', 'page.subnetsVLANs')}
                </Link>
                {tx('wifi-guest', 'page.itCanReachExactlyWhatYouChoose')}
              </p>
            </CardContent>
          </Card>
        ) : (
          list(
            nets.length === 1 ? tx('wifi-guest', 'page.yourGuestNetwork') : tx('wifi-guest', 'page.yourGuestNetworks'),
            tx('wifi-guest', 'page.onTheAirNowWithItsDevices'),
            nets,
          )
        )}
        {others.length > 0 &&
          list(
            tx('wifi-guest', 'page.otherNetworks'),
            tx('wifi-guest', 'page.madeForYourOwnThingsRatherThan'),
            others,
            <>
              {tx('wifi-guest', 'page.subnetsWithWiFiOfTheirOwn')}{' '}
              <Link {...pageLink('subnets')} className="font-medium link">
                {tx('wifi-guest', 'page.subnetsVLANs')}
              </Link>
              .
            </>,
          )}
        {only !== undefined && <ConnectedNow guests={guests?.[only.id]} on={only.form.wifi.enabled} />}
      </div>

      {open !== undefined && (
        <SubnetSheet
          key={open.id}
          data={data}
          id={open.id}
          added={open.added}
          links={live?.links}
          onClose={() => {
            setOpen(undefined);
          }}
          onSubmit={submit}
          onRemove={() => {
            setRemoving(open.id);
          }}
          onKind={(kind) => {
            const id = kind === 'visitors' ? data.freeGuestIds[0] : data.freeIds[0];
            if (id !== undefined) setOpen({ id, added: kind });
          }}
          wed={{ on: wed.on, offChanges: () => wed.offChanges() }}
        />
      )}
      <RemoveDialog
        data={data}
        id={removing}
        onCancel={() => {
          setRemoving(undefined);
        }}
        onRemove={() => {
          const id = removing;
          setRemoving(undefined);
          if (id === undefined) return;
          setOpen(undefined);
          void apply(saveChanges(withoutNetwork(form, id), form, data));
        }}
      />
    </>
  );
}
