import { useQueryClient } from '@tanstack/react-query';
import { RefreshCwIcon } from 'lucide-react';
import { useState, type ReactElement } from 'react';
import { Button } from '@/components/ui/button';
import { tx } from '@/i18n/core';
import { runPing } from '../diagnostics/api';
import type { Device } from './api';
import { clientsQueries } from './queries';

/** Only on request, for one address on the client's local interface.
 * A ping makes the kernel resolve the address. A reply from another MAC
 * must never make the reservation's owner appear to have replied. */
export function ConnectionCheck({ device }: { device: Device }): ReactElement | null {
  const client = useQueryClient();
  const [checking, setChecking] = useState(false);
  const [message, setMessage] = useState('');
  const { ip, checkVia, otherMac } = device;
  if (otherMac !== undefined && ip !== undefined)
    return (
      <p className="py-2 text-sm wrap-anywhere text-warning" role="status">
        {tx('clients', 'connection.conflict', { ip, mac: otherMac })}
      </p>
    );
  if (ip === undefined || checkVia === undefined || device.online) return null;
  const check = async () => {
    setChecking(true);
    setMessage('');
    try {
      const result = await runPing({ host: ip, device: checkVia, family: 'ipv4', count: 1, timeout: 1 });
      // Refresh the list and the sheet from one reading. loadClients checks
      // which MAC owns the address and shows a conflict on the original row.
      const { devices } = await client.query({ ...clientsQueries.devices(), staleTime: 0 });
      const current = devices.find((d) => d.mac === device.mac);
      if (current?.online !== true && current?.otherMac === undefined) {
        setMessage(
          // of one behind a repeater, only a reply says anything
          tx(
            'clients',
            (current?.unknown === true && current.behind === undefined) || result.error !== undefined
              ? 'connection.failed'
              : 'connection.noReply',
          ),
        );
      }
    } catch {
      setMessage(tx('clients', 'connection.failed'));
    } finally {
      setChecking(false);
    }
  };
  return (
    <div className="grid justify-items-start gap-1 border-b py-2">
      <Button type="button" size="sm" variant="outline" disabled={checking} onClick={() => void check()}>
        <RefreshCwIcon className={checking ? 'animate-spin motion-reduce:animate-none' : undefined} />
        {tx('clients', checking ? 'connection.checking' : 'connection.check')}
      </Button>
      <p className="text-xs wrap-anywhere text-muted-foreground" role="status">
        {message !== '' ? message : tx('clients', 'connection.help', { ip })}
      </p>
    </div>
  );
}
