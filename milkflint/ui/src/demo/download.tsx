import { tx } from '@/i18n/core';
import { DownloadIcon } from 'lucide-react';
import { type ReactElement, useEffect } from 'react';
import './download.css';

/** MilkFlint's published images: the public fork's releases (as on Upgrade). */
const RELEASES = 'https://github.com/OddBlueDog/openwrt/releases';

/**
 * A release newer than the one the demo was recorded on, when the demo is
 * built with one (VITE_DEMO_RELEASE=1.0.0b4 pnpm build:demo): the button
 * goes to it, so the demo needn't be recorded again for its link to follow.
 */
const newer: unknown = import.meta.env['VITE_DEMO_RELEASE'];
const NEWER = typeof newer === 'string' && newer !== '' ? newer : undefined;

/** A release ("1.0.0b2") has its own page; the list when there's none. */
function releaseUrl(version: string | undefined): string {
  return version !== undefined && /^[\w.-]+$/.test(version) ? `${RELEASES}/tag/milkflint-${version}` : RELEASES;
}

/**
 * The demo's way to the real thing: a button floating at the bottom right,
 * in a close aura of blue and violet that ebbs and swells unevenly, to the
 * release of the firmware the demo shows (its board's release version), or
 * to the newer one it was built with. The page's own bottom bars (Save, the
 * toasts) move up above it while it's there.
 * Loaded by the demo build only (components/layout/app-shell.tsx). Its blue
 * and violet are its own on every theme, so it lives here, out of the
 * design-token check, with the rest of the demo.
 */
export default function DemoDownload({ version }: { version: string | undefined }): ReactElement {
  useEffect(() => {
    document.documentElement.setAttribute('data-demo-download', '');
    return () => {
      document.documentElement.removeAttribute('data-demo-download');
    };
  }, []);
  return (
    <a href={releaseUrl(NEWER ?? version)} target="_blank" rel="noopener noreferrer" className="mf-download">
      <span aria-hidden="true" className="mf-download__aura" />
      <span aria-hidden="true" className="mf-download__swell mf-download__swell--a" />
      <span aria-hidden="true" className="mf-download__swell mf-download__swell--b" />
      <span aria-hidden="true" className="mf-download__swell mf-download__swell--c" />
      <DownloadIcon aria-hidden="true" />
      {tx('shell', 'demo.download')}
    </a>
  );
}
