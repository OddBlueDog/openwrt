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
        title="Make a key"
        action={
          <Segmented
            label="Your computer"
            value={os}
            onChange={setOs}
            options={[
              { value: 'mac', label: 'Mac' },
              { value: 'linux', label: 'Linux' },
              { value: 'windows', label: 'Windows' },
            ]}
          />
        }
      />
      <CardContent className="flex flex-col gap-4 text-sm">
        <div className="flex flex-col gap-2">
          <Segmented label="Key type" value={choice} onChange={onChange} options={options} />
          <div aria-live="polite" className="text-muted-foreground">
            {choice === '384' && (
              <p>
                ECDSA P-384 is the default in Dropbear 2026.95. It’s a good choice for everyday sign-ins.
                {!options.some((o) => o.value === '521') && ' P-521 needs a firmware build that supports it.'}
              </p>
            )}
            {choice === '521' && (
              <p>
                ECDSA P-521 offers a larger security margin than P-384. It takes more work at sign-in and won’t slow file
                transfers.
              </p>
            )}
            {choice === 'security' && (
              <p>
                Use a FIDO2 security key that supports Ed25519 and an OpenSSH client with FIDO support. Touch the key when
                prompted.
              </p>
            )}
            {choice === 'rsa' && (
              <Note tone="warning" icon={<TriangleAlertIcon />}>
                {verified ? 'This build lacks P-384 and P-521.' : 'Couldn’t check which ECDSA curves this router accepts.'} RSA
                4096 is a compatible alternative.
              </Note>
            )}
          </div>
        </div>
        <ol className="flex flex-col gap-4">
          <Step n={1} title={os === 'windows' ? 'In PowerShell, make the key' : 'In Terminal, make the key'}>
            <Command label="key generation command">{guide.make}</Command>
            <p>Use a passphrase. If the file exists, decline to overwrite it and use a different name in all three steps.</p>
          </Step>
          <Step n={2} title={os === 'linux' ? 'Show the public key' : 'Copy the public key'}>
            <Command label="public key command">{guide.copy}</Command>
            <p>
              Paste the full line from the .pub file. Check that the fingerprint matches the one shown by ssh-keygen, then select{' '}
              <strong>Add key</strong>.
            </p>
          </Step>
          <Step n={3} title="Test the new key in a second terminal">
            {guide.test === undefined ? (
              <p>Check that an SSH server is on and has a valid address and port in SSH settings.</p>
            ) : (
              <Command label="sign-in test command">{guide.test}</Command>
            )}
            <p>
              Keep your current session open until the new key works. Then you can remove an old key or turn off password logins.
            </p>
          </Step>
        </ol>
        <MoreSettings title="Check OpenSSH support" summary={undefined} layout="stacked">
          <div className="flex flex-col gap-2 text-muted-foreground">
            <p>
              On macOS, Linux or Windows, look for <code className="break-all">{guide.type}</code> in your client’s list.
            </p>
            <Command label="client support command">ssh -Q key</Command>
            {choice === 'security' && <p>The client also needs a working FIDO provider. On macOS, try Homebrew’s OpenSSH.</p>}
            {choice === 'rsa' && (
              <p>Use a current client with RSA SHA-2 signatures. The public key file still starts with ssh-rsa.</p>
            )}
            <p>
              P-384 and P-521 are classical signing keys. Dropbear doesn’t yet accept ML-DSA for sign-in. It can negotiate a
              hybrid post-quantum exchange for the session separately.
            </p>
          </div>
        </MoreSettings>
      </CardContent>
    </Card>
  );
}
