// What the Internet and Multi-WAN pages and Home read of the USB port (see
// ARCHITECTURE.md).
import { useMutation, useQueryClient, type UseMutationResult } from '@tanstack/react-query';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { connectModem, getCarrying, getUsbStatus, loadUsbConfig, type UsbConfig, type UsbStatus } from './api';

const STATUS_KEY = ['usb-internet', 'status'] as const;

export const usbQueries = {
  status: (every = 5_000): LiveQuery<UsbStatus | null> => liveQuery(STATUS_KEY, getUsbStatus, every),
  carrying: (): LiveQuery<string[]> => liveQuery(['usb-internet', 'carrying'], getCarrying, 10_000),
  config: (): RouterQuery<UsbConfig> => settingsQuery(['usb-internet', 'config'], loadUsbConfig),
};

export type ConnectModem = UseMutationResult<UsbStatus, Error, { pin?: string; confirm?: boolean }>;

/** connectModem, showing what it answered at once. */
export function useConnectModem(): ConnectModem {
  const client = useQueryClient();
  return useMutation({
    mutationFn: connectModem,
    // the PIN is in its variables
    gcTime: 0,
    onSuccess: (status) => {
      client.setQueryData(STATUS_KEY, status);
    },
  });
}
