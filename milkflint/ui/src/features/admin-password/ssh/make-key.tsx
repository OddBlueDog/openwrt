import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { CopyButton } from '@/components/copy-button';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { Card, CardContent } from '@/components/ui/card';
import { Segmented } from '@/components/ui/segmented';
import { type KeyChoice, keyGuide, type KeySelection, type Os } from './key-guide';

function Step({ n, title, children }: { n: number; title: string; children: ReactNode }): ReactElement {
  return (
    <li className="grid grid-cols-[1.5rem_minmax(0,1fr)] gap-x-2 gap-y-1">
      <span className="flex size-6 items-center justify-center rounded-full bg-muted text-xs font-medium tabular">{n}</span>
      <p className="self-center font-medium">{title}</p>
      <div className="col-start-2 flex flex-col gap-1 text-muted-foreground">{children}</div>
    </li>
  );
}

function Command({ label, children }: { label: string; children: string }): ReactElement {
  return (
    <div className="flex items-start gap-1 rounded-md bg-muted py-1 pr-1 pl-3">
      <pre className="min-w-0 flex-1 py-1 font-mono text-xs wrap-anywhere whitespace-pre-wrap text-foreground">{children}</pre>
      <CopyButton key={children} value={children} label={label} size="sm" />
    </div>
  );
}

export function MakeKeyCard({
  selection,
  onChange,
  port,
}: {
  selection: KeySelection;
  onChange: (choice: KeyChoice) => void;
  port: string | undefined;
}): ReactElement {
  const [os, setOs] = useState<Os>(() =>
    navigator.userAgent.includes('Win') ? 'windows' : navigator.userAgent.includes('Mac') ? 'mac' : 'linux',
  );
  const { choice, options, verified } = selection;
  const guide = keyGuide(choice, os, window.location.hostname, port);
  return (
    <Card>
      <CardHeading
        title={tx('admin-password', 'makeKey.makeAKey')}
        action={
          <Segmented
            label={tx('admin-password', 'makeKey.yourComputer')}
            value={os}
            onChange={setOs}
            options={[
              { value: 'mac', label: tx('admin-password', 'makeKey.mac') },
              { value: 'linux', label: tx('admin-password', 'makeKey.linux') },
              { value: 'windows', label: tx('admin-password', 'makeKey.windows') },
            ]}
          />
        }
      />
      <CardContent className="flex flex-col gap-4 text-sm">
        <div className="flex flex-col gap-2">
          <Segmented label={tx('admin-password', 'makeKey.keyType')} value={choice} onChange={onChange} options={options} />
          <div aria-live="polite" className="text-muted-foreground">
            {choice === '384' && (
              <p>
                {tx('admin-password', 'makeKey.eCDSAP384IsTheDefaultIn')}
                {!options.some((o) => o.value === '521') && tx('admin-password', 'makeKey.p521NeedsAFirmwareBuildThat')}
              </p>
            )}
            {choice === '521' && <p>{tx('admin-password', 'makeKey.eCDSAP521OffersALargerSecurity')}</p>}
            {choice === 'security' && <p>{tx('admin-password', 'makeKey.useAFIDO2SecurityKeyThatSupports')}</p>}
            {choice === 'rsa' && (
              <Note tone="warning" icon={<TriangleAlertIcon />}>
                <T
                  ns="admin-password"
                  k="makeKey.rSA4096IsACompatibleAlternative"
                  values={{
                    value: verified
                      ? tx('admin-password', 'makeKey.thisBuildLacksP384AndP')
                      : tx('admin-password', 'makeKey.couldntCheckWhichECDSACurvesThisRouter'),
                  }}
                />
              </Note>
            )}
          </div>
        </div>
        <ol className="flex flex-col gap-4">
          <Step
            n={1}
            title={
              os === 'windows'
                ? tx('admin-password', 'makeKey.inPowerShellMakeTheKey')
                : tx('admin-password', 'makeKey.inTerminalMakeTheKey')
            }
          >
            <Command label={tx('admin-password', 'makeKey.keyGenerationCommand')}>{guide.make}</Command>
            <p>{tx('admin-password', 'makeKey.useAPassphraseIfTheFileExists')}</p>
          </Step>
          <Step
            n={2}
            title={
              os === 'linux' ? tx('admin-password', 'makeKey.showThePublicKey') : tx('admin-password', 'makeKey.copyThePublicKey')
            }
          >
            <Command label={tx('admin-password', 'makeKey.publicKeyCommand')}>{guide.copy}</Command>
            <p>
              {tx('admin-password', 'makeKey.pasteTheFullLineFromThePub')} <strong>{tx('admin-password', 'tab.addKey')}</strong>.
            </p>
          </Step>
          <Step n={3} title={tx('admin-password', 'makeKey.testTheNewKeyInASecond')}>
            {guide.test === undefined ? (
              <p>{tx('admin-password', 'makeKey.checkThatAnSSHServerIsOn')}</p>
            ) : (
              <Command label={tx('admin-password', 'makeKey.signInTestCommand')}>{guide.test}</Command>
            )}
            <p>{tx('admin-password', 'makeKey.keepYourCurrentSessionOpenUntilThe')}</p>
          </Step>
        </ol>
        <MoreSettings title={tx('admin-password', 'makeKey.checkOpenSSHSupport')} summary={undefined} layout="stacked">
          <div className="flex flex-col gap-2 text-muted-foreground">
            <p>
              <T ns="admin-password" k="makeKey.supportList" values={{ type: <code className="break-all">{guide.type}</code> }} />
            </p>
            <Command label={tx('admin-password', 'makeKey.clientSupportCommand')}>ssh -Q key</Command>
            {choice === 'security' && <p>{tx('admin-password', 'makeKey.theClientAlsoNeedsAWorkingFIDO')}</p>}
            {choice === 'rsa' && <p>{tx('admin-password', 'makeKey.useACurrentClientWithRSASHA')}</p>}
            <p>{tx('admin-password', 'makeKey.p384AndP521AreClassical')}</p>
          </div>
        </MoreSettings>
      </CardContent>
    </Card>
  );
}
