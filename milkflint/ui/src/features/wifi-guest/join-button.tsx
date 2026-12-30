import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// The QR code to join a network, small, opening a larger one (one per band
// when the bands differ): on Guest Wi-Fi's list and in a subnet's sheet.
import { type ReactElement, useState } from 'react';
import { QrCode } from '@/components/qr-code';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { wifiQrText } from '@/lib/qr';
import type { JoinCode } from './model';

/** The QR code to join, small, opening a larger one (one per band when the bands differ). */
export function JoinButton({ label, codes }: { label: string; codes: readonly JoinCode[] }): ReactElement | null {
  const [open, setOpen] = useState(false);
  const first = codes[0];
  if (first === undefined) return null;
  return (
    <>
      <button
        type="button"
        onClick={() => {
          setOpen(true);
        }}
        aria-label={tx('wifi-guest', 'join.show', { label })}
        className="flex shrink-0 cursor-pointer items-center gap-2 rounded-lg border bg-card p-1 pr-3 text-sm font-medium transition-colors duration-fast hover:border-primary"
      >
        <span className="rounded-md bg-white p-0.5" aria-hidden>
          <QrCode
            text={wifiQrText(first.ssid, first.encryption, first.password, first.hidden)}
            label={tx('wifi-guest', 'join.qr')}
            className="block size-10"
          />
        </span>
        {tx('wifi-guest', 'join.button')}
      </button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              <T ns="wifi-guest" k="join.title" values={{ label }} />
            </DialogTitle>
            <DialogDescription>{tx('wifi-guest', 'join.description')}</DialogDescription>
          </DialogHeader>
          <div className="flex flex-wrap justify-center gap-6">
            {codes.map((c) => (
              <figure key={c.key} className="flex flex-col items-center gap-1.5">
                <QrCode
                  text={wifiQrText(c.ssid, c.encryption, c.password, c.hidden)}
                  label={tx('wifi-guest', 'join.qrFor', { ssid: c.ssid })}
                  className="size-56 rounded-lg border bg-white p-1"
                />
                <figcaption className="text-xs text-muted-foreground">
                  {c.band === undefined ? c.ssid : `${c.ssid} · ${c.band}`}
                </figcaption>
              </figure>
            ))}
          </div>
        </DialogContent>
      </Dialog>
    </>
  );
}
