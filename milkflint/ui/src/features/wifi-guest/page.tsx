// Guest Wi-Fi: the visitors' front door to the guest networks. Each one is a
// subnet like any other (Subnets & VLANs lists it too, and edits it with the
// same sheet); this page is what a host needs: each guest network on or off,
// its Wi-Fi name, the devices on it now and the QR code to join, and a new
// one made for visitors in a click. Up to three, guest to guest3: Home's
// Guest Wi-Fi card and Device control's switch know them by those names.
import { useSuspenseQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { PlusIcon } from 'lucide-react';
import { type ReactElement, useCallback, useState } from 'react';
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
import { pageHost, saveRisks } from '../vlans/risks';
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
  const forms = nets.map((n) => n.form);
  // the devices on every guest network, in one look at the access points
  const guests = useLive({ ...guestQueries.clients(), enabled: nets.length > 0 }).data;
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
  const only = nets.length === 1 ? nets[0] : undefined;

  return (
    <>
      <PageHeader
        title="Guest Wi-Fi"
        description="Wi-Fi of its own for visitors: the internet, but none of your devices. Each guest network is a subnet, on Subnets & VLANs too."
        actions={
          nets.length > 0 &&
          freeGuest !== undefined && (
            <Button variant="outline" onClick={add}>
              <PlusIcon />
              Add a guest network
            </Button>
          )
        }
      />
      <div className="flex flex-col gap-4">
        {wed.on && nets.length > 0 && (
          <WedNotice title="Speed limits are off: hardware offloading (WED) is on">
            The router’s chip forwards established connections by itself, past a guest network’s speed limit, so the limits were
            turned off for it. They come back as they were when WED is turned off; setting one here turns WED off instead. Guests
            are still kept apart from your devices.
          </WedNotice>
        )}
        <ApplyStatus state={state} />
        {nets.length === 0 ? (
          <Card>
            <CardHeading
              title="No guest network yet"
              description="A Wi-Fi name of its own for visitors, with a code to join by camera and, if you like, a speed limit. Every setting can change before it’s saved."
            />
            <CardContent className="flex flex-col items-start gap-3">
              <Button onClick={add}>
                <PlusIcon />
                Add a guest network
              </Button>
              <p className="text-sm text-muted-foreground">
                For smart-home devices, cameras or a work laptop, add a subnet on{' '}
                <Link {...pageLink('subnets')} className="font-medium link">
                  Subnets &amp; VLANs
                </Link>
                : it can reach exactly what you choose.
              </p>
            </CardContent>
          </Card>
        ) : (
          <>
            <GuestList
              nets={forms}
              radios={data.ctx.radios}
              guests={guests}
              busy={state.phase === 'applying'}
              onToggle={toggle}
              onEdit={(id) => {
                setOpen({ id, added: undefined });
              }}
            />
            {only !== undefined && <ConnectedNow guests={guests?.[only.id as keyof typeof guests]} on={only.form.wifi.enabled} />}
          </>
        )}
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
