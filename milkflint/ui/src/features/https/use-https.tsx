import { T, tx } from '@/i18n';
// What the HTTPS part of Router access reads and does: uhttpd's settings
// and what the running web server does, the form, the save and a new
// certificate; and the answer it gives at the top of the page.
import { useQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { ChevronRightIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, useCallback, useMemo, useState } from 'react';
import { Badge } from '@/components/ui/badge';
import { type ApplyState, useApply } from '@/hooks/use-apply';
import { type SettingsForm, useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { pageLink } from '@/lib/router';
import { errorMessage } from '@/lib/utils';
import type { HttpsStatus, Loaded } from './api';
import { type Certificate, formatFingerprint, fromBase64, parseCertificate } from './certificate';
import { formOf, type HttpsForm, httpsFormSchema, moveTo, pageUrl, toChanges } from './model';
import { httpsQueries, useRenewCertificate } from './queries';

export type { Loaded } from './api';

/** What the form holds before the settings are read (it isn't shown until they are). */
const NOT_READ: HttpsForm = { https: false, redirect: false };

export type Renew =
  { phase: 'idle' | 'confirm' | 'busy' } | { phase: 'done'; https: boolean } | { phase: 'failed'; message: string };

/** Why this firmware can't serve HTTPS. */
export function cantServeText(s: HttpsStatus): string {
  return s.tls ? tx('https', 'serve.noGenerator') : tx('https', 'serve.noTls');
}

/** HTTPS works with this firmware: the TLS library, and a certificate or a way to make one. */
export function canServe(s: HttpsStatus): boolean {
  return s.tls && (s.generator || (s.cert !== undefined && s.cert !== null));
}

export interface Https {
  data: Loaded | undefined;
  error: unknown;
  loading: boolean;
  reload: () => void;
  /** The form's values; undefined until the settings are read (or when uhttpd has none). */
  form: HttpsForm | undefined;
  /** The form itself, for its fields. */
  settings: SettingsForm<HttpsForm>;
  dirty: boolean;
  revert: () => void;
  save: () => void;
  state: ApplyState;
  /** Forget the last save's outcome (a field changed since). */
  resetState: () => void;
  renew: Renew;
  setRenew: (r: Renew) => void;
  startRenew: () => void;
  parsed: Certificate | undefined;
  fingerprint: string | undefined;
}

/** Everything the HTTPS part of the page reads and does, for its answer, its cards and the save bar. */
export function useHttps(): Https {
  const query = useQuery(httpsQueries.settings());
  const { data, refetch } = query;
  const reload = useCallback(() => {
    void refetch();
  }, [refetch]);
  // uhttpd restarts a second or so after a save: look again after that
  const onApplied = useCallback(() => {
    window.setTimeout(reload, 2500);
  }, [reload]);
  const { state, apply, applyAndMove, reset } = useApply(onApplied);
  const renewal = useRenewCertificate();
  const [renew, setRenew] = useState<Renew>({ phase: 'idle' });
  const config = data?.config;
  const saved = useMemo(() => (config === undefined ? NOT_READ : formOf(config)), [config]);
  const settings = useSettingsForm({
    schema: httpsFormSchema,
    saved,
    onSave: (values) => {
      if (config === undefined) return undefined;
      const changes = toChanges(values, config);
      const next = moveTo(values, config, window.location);
      return next === undefined ? apply(changes) : applyAndMove(changes, next);
    },
  });
  const values = useFormValues(settings.form);
  const startRenew = (): void => {
    setRenew({ phase: 'busy' });
    renewal.mutate(undefined, {
      onSuccess: () => {
        const https = window.location.protocol === 'https:';
        setRenew({ phase: 'done', https });
        // over HTTP the page carries on: show the new one once uhttpd has made it
        if (!https) window.setTimeout(reload, 4000);
      },
      onError: (err) => {
        setRenew({ phase: 'failed', message: errorMessage(err) });
      },
    });
  };
  const cert = data?.status.cert;
  return {
    data,
    error: query.error ?? undefined,
    loading: query.isPending,
    reload,
    form: config === undefined ? undefined : values,
    settings,
    dirty: settings.dirty,
    revert: settings.discard,
    save: settings.save,
    state,
    resetState: reset,
    renew,
    setRenew,
    startRenew,
    parsed: cert === undefined || cert === null ? undefined : parseCertificate(fromBase64(cert.der)),
    fingerprint: cert?.sha256 === undefined || cert.sha256 === null ? undefined : formatFingerprint(cert.sha256),
  };
}

const link = 'link inline-flex w-fit items-center gap-0.5 text-sm font-medium underline-offset-4';

/** The address this page answers at over HTTPS, without the page's own path. */
function siteOf(status: HttpsStatus): string {
  return pageUrl('https', window.location.hostname, status.https).replace(/milkflint\/#\/https$/, '');
}

/**
 * The answer about HTTPS: on or off, whether the web server serves it now,
 * and what to do when it can't. For the page's opening card.
 */
export function httpsAnswer(h: Https): { badge: ReactElement; text: ReactNode; next?: ReactNode } {
  const status = h.data?.status;
  const config = h.data?.config;
  if (status === undefined)
    return {
      badge: <Badge variant="secondary">{tx('https', 'answer.checking.badge')}</Badge>,
      text: tx('https', 'answer.checking.text'),
    };
  if (config === undefined) {
    return {
      badge: <Badge variant="warning">{tx('https', 'answer.noSettings.badge')}</Badge>,
      text: tx('https', 'answer.noSettings.text'),
      next: (
        <Link {...pageLink('backup-reset')} className={link}>
          {tx('https', 'answer.noSettings.next')}
          <ChevronRightIcon className="size-4" />
        </Link>
      ),
    };
  }
  if (!canServe(status)) {
    return {
      badge: <Badge variant="warning">{tx('https', 'answer.cantServe.badge')}</Badge>,
      text: tx('https', 'answer.cantServe.text', { reason: cantServeText(status) }),
      next: (
        <Link {...pageLink('upgrade')} className={link}>
          {tx('https', 'answer.cantServe.next')}
          <ChevronRightIcon className="size-4" />
        </Link>
      ),
    };
  }
  if (!formOf(config).https)
    return {
      badge: <Badge variant="secondary">{tx('https', 'answer.off.badge')}</Badge>,
      text: tx('https', 'answer.off.text'),
    };
  if (status.https.length === 0) {
    return {
      badge: <Badge variant="warning">{tx('https', 'answer.notAnswering.badge')}</Badge>,
      text: tx('https', 'answer.notAnswering.text'),
      next: (
        <Link {...pageLink('backup-reset')} className={link}>
          {tx('https', 'answer.notAnswering.next')}
          <ChevronRightIcon className="size-4" />
        </Link>
      ),
    };
  }
  const site = siteOf(status);
  const shown =
    window.location.protocol === 'https:' ? (
      <span className="font-mono text-foreground">{site}</span>
    ) : (
      <a href={pageUrl('https', window.location.hostname, status.https)} className="font-mono font-medium text-primary underline">
        {site}
      </a>
    );
  return {
    badge: <Badge variant="success">{tx('https', 'answer.on.badge')}</Badge>,
    text: status.redirect ? (
      <T ns="https" k="answer.on.redirect" values={{ site: shown }} />
    ) : (
      <T ns="https" k="answer.on.alsoHttp" values={{ site: shown }} />
    ),
  };
}
