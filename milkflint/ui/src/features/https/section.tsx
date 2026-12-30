import { tx } from '@/i18n/core';
// HTTPS on the Router access page: whether this page and LuCI answer over
// HTTPS, "Always use HTTPS", and the certificate browsers are shown. uhttpd
// keeps the settings (/etc/config/uhttpd, section main); the router side
// (milkflint.https) says what the running web server does and makes a new
// certificate. #/https lands here.
import { pageLink } from '@/lib/router';
import { Link } from '@tanstack/react-router';
import { InfoIcon, LoaderCircleIcon, LockIcon, RefreshCwIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useEffect, useState } from 'react';
import { CardHeading, InfoRow } from '@/components/card-heading';
import { FormField } from '@/components/form';
import { Note } from '@/components/note';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Switch } from '@/components/ui/switch';
import { T, useT } from '@/i18n';
import { dateTimeFormat, carryOn } from '@/i18n/intl';
import { canServe, cantServeText, type Https } from './use-https';

const date = (d: Date): string => dateTimeFormat({ day: 'numeric', month: 'short', year: 'numeric' }).format(d);

/** The HTTPS settings; `id` is where #/https scrolls to. */
export function HttpsCard({ h, id }: { h: Https; id: string }): ReactElement | null {
  const t = useT('https');
  const { data, form } = h;
  const config = data?.config;
  const status = data?.status;
  const fields = h.settings.form;
  if (form === undefined || config === undefined || status === undefined) return null;
  const serve = canServe(status);
  // a change makes the last save's outcome old news
  const listeners = { onChange: h.resetState };
  return (
    <Card id={id} className="scroll-mt-6">
      <CardHeading
        title="HTTPS"
        description={t('card.description')}
        action={
          <fields.Field name="https" listeners={listeners}>
            {(field) => (
              <Switch
                checked={field.state.value}
                // the firmware can't serve it: it can be turned off, not on
                disabled={!serve && !field.state.value}
                onCheckedChange={(v) => {
                  field.handleChange(v);
                }}
                aria-label={tx('https', 'card.switch')}
              />
            )}
          </fields.Field>
        }
      />
      <CardContent className="flex flex-col gap-3">
        <div className="divide-y border-t">
          <fields.Field name="redirect" listeners={listeners}>
            {(field) => (
              <FormField
                field={field}
                id="https-redirect"
                label={tx('https', 'redirect.label')}
                hint={tx('https', 'redirect.hint')}
                why={
                  <>
                    {tx('https', 'section.offHTTPKeepsWorkingBesideHTTPSOn')}{' '}
                    <span className="font-mono">{'redirect_https'}</span>
                    {carryOn(tx('https', 'section.option'))}
                  </>
                }
              >
                {(control) => (
                  <Switch
                    {...control}
                    checked={form.https && field.state.value}
                    disabled={!form.https || !serve}
                    onCheckedChange={(v) => {
                      field.handleChange(v);
                    }}
                  />
                )}
              </FormField>
            )}
          </fields.Field>
        </div>
        {!serve && (
          <Note
            tone="warning"
            icon={<TriangleAlertIcon />}
            title={form.https ? t('serve.title.onNotServed') : t('serve.title.cantTurnOn')}
            className="border-t pt-3"
          >
            {cantServeText(status)}{' '}
            <Link {...pageLink('upgrade')} className="font-medium link underline-offset-4">
              {tx('https', 'answer.cantServe.next')}
            </Link>{' '}
            {tx('https', 'section.toAMilkFlintReleaseWhichIncludesIt')}
          </Note>
        )}
        {serve && form.https && (
          <Note tone="info" icon={<InfoIcon />} className="border-t pt-3">
            {t('card.firstTime')}
          </Note>
        )}
      </CardContent>
    </Card>
  );
}

/** The certificate browsers are shown, and a new one on request. */
export function CertificateCard({ h }: { h: Https }): ReactElement | null {
  const t = useT('https');
  const { parsed, fingerprint, renew } = h;
  const status = h.data?.status;
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => {
      setNow(Date.now());
    }, 60_000);
    return () => {
      window.clearInterval(timer);
    };
  }, []);
  if (status === undefined || h.data?.config === undefined) return null;
  const canRenew = status.own && status.generator;
  const present = status.cert !== undefined && status.cert !== null;
  const expired = parsed !== undefined && parsed.notAfter.getTime() < now;
  return (
    <Card>
      <CardHeading
        title={t('certificate.title')}
        description={t('certificate.description')}
        action={
          canRenew ? (
            <Button
              variant="outline"
              size="sm"
              disabled={renew.phase === 'busy'}
              onClick={() => {
                h.setRenew({ phase: 'confirm' });
              }}
            >
              {renew.phase === 'busy' ? <LoaderCircleIcon className="animate-spin" /> : <RefreshCwIcon />}
              {t('certificate.renew')}
            </Button>
          ) : undefined
        }
      />
      <CardContent className="flex flex-col gap-3">
        {renew.phase === 'done' && (
          <Note tone="success" icon={<RefreshCwIcon />} title={t('certificate.done.title')}>
            {renew.https ? (
              <>
                {t('certificate.done.https')}{' '}
                <T
                  ns="https"
                  k="certificate.done.reload"
                  values={{
                    reload: (c) => (
                      <button
                        type="button"
                        className="cursor-pointer font-medium text-primary underline"
                        onClick={() => {
                          window.location.reload();
                        }}
                      >
                        {c}
                      </button>
                    ),
                  }}
                />
              </>
            ) : (
              t('certificate.done.http')
            )}
          </Note>
        )}
        {renew.phase === 'failed' && (
          <Note tone="destructive" icon={<TriangleAlertIcon />} title={t('certificate.failed.title')}>
            {renew.message}
          </Note>
        )}
        {!present ? (
          <p className="text-sm text-muted-foreground">{t('certificate.none')}</p>
        ) : (
          <div className="flex flex-col">
            {fingerprint !== undefined && (
              <div className="flex flex-col gap-1 border-b py-2.5 text-sm">
                <span className="text-muted-foreground">{t('certificate.fingerprint')}</span>
                <span className="font-mono text-xs break-all">{fingerprint}</span>
              </div>
            )}
            {parsed === undefined ? (
              <InfoRow label={t('certificate.details.label')}>{t('certificate.details.unreadable')}</InfoRow>
            ) : (
              <div className="grid gap-x-8 sm:grid-cols-2 [&>*:last-child]:border-b-0 sm:[&>*:nth-last-child(2)]:border-b-0">
                {parsed.commonName !== undefined && <InfoRow label={t('certificate.name')}>{parsed.commonName}</InfoRow>}
                {parsed.altNames.length > 0 && <InfoRow label={t('certificate.for')}>{parsed.altNames.join(', ')}</InfoRow>}
                <InfoRow label={t('certificate.issuedBy.label')}>
                  {parsed.selfSigned ? t('certificate.issuedBy.self') : t('certificate.issuedBy.authority')}
                </InfoRow>
                <InfoRow label={t('certificate.validFrom')}>{date(parsed.notBefore)}</InfoRow>
                <InfoRow label={t('certificate.validUntil')}>
                  {expired && (
                    <Badge variant="destructive" className="mr-2">
                      {t('certificate.expired.badge')}
                    </Badge>
                  )}
                  {date(parsed.notAfter)}
                </InfoRow>
              </div>
            )}
          </div>
        )}
        {expired && canRenew && <p className="text-sm text-muted-foreground">{t('certificate.expired.hint')}</p>}
      </CardContent>
      <Dialog
        open={renew.phase === 'confirm'}
        onOpenChange={(open) => {
          if (!open) h.setRenew({ phase: 'idle' });
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t('confirm.title')}</DialogTitle>
            <DialogDescription>{t('confirm.description')}</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                h.setRenew({ phase: 'idle' });
              }}
            >
              {t('confirm.cancel')}
            </Button>
            <Button onClick={h.startRenew}>{t('confirm.renew')}</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Card>
  );
}

/** After a save that moves this page to the other protocol: where it carries on. */
export function Moved({ url, fingerprint }: { url: string; fingerprint: string | undefined }): ReactElement {
  const t = useT('https');
  const https = url.startsWith('https:');
  return (
    <Alert variant="info">
      <LockIcon />
      <AlertTitle>{t('moved.title', { protocol: https ? 'HTTPS' : 'HTTP' })}</AlertTitle>
      <AlertDescription>
        <p>
          <T
            ns="https"
            k="moved.open"
            values={{
              url: (
                <a href={url} className="font-mono font-medium text-primary underline">
                  {url}
                </a>
              ),
            }}
          />
        </p>
        {https && (
          <p className="mt-1">
            {t('moved.warn')}{' '}
            {fingerprint === undefined ? (
              t('moved.fingerprintLater')
            ) : (
              <T
                ns="https"
                k="moved.checkFingerprint"
                values={{ fingerprint: <span className="font-mono text-xs break-all">{fingerprint}</span> }}
              />
            )}
          </p>
        )}
      </AlertDescription>
    </Alert>
  );
}
