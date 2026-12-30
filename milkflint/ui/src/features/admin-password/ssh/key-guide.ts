import { tx } from '@/i18n/core';
// One choice drives all three commands and the public key example. These
// are OpenSSH commands to run on the user's computer, never on the router.
import { type Curve, preferredCurves } from './keys';

export type Os = 'mac' | 'linux' | 'windows';
export type KeyChoice = '384' | '521' | 'rsa' | 'security';

export interface KeySelection {
  options: { value: KeyChoice; label: string }[];
  choice: KeyChoice;
  placeholder: string;
  verified: boolean;
}

export function keySelection(curves: readonly Curve[] | undefined, selected: KeyChoice): KeySelection {
  const options: KeySelection['options'] = preferredCurves(curves).map((c) => ({
    value: `${c}`,
    label: `P-${c}`,
  }));
  if (options.length === 0) options.push({ value: 'rsa', label: 'RSA 4096' });
  options.push({ value: 'security', label: tx('admin-password', 'keyGuide.securityKey') });
  const choice = options.find((o) => o.value === selected)?.value ?? options[0]?.value ?? 'rsa';
  const placeholder = tx('admin-password', 'keyGuide.pasteOnePublicKeyPerLineOr', { value: keySpec(choice).type });
  return { options, choice, placeholder, verified: curves !== undefined };
}

function keySpec(choice: KeyChoice) {
  switch (choice) {
    case '384':
    case '521':
      return { type: `ecdsa-sha2-nistp${choice}`, args: `ecdsa -b ${choice}`, name: `milkflint_p${choice}` };
    case 'rsa':
      return { type: 'ssh-rsa', args: 'rsa -b 4096', name: 'milkflint_rsa' };
    case 'security':
      return { type: 'sk-ssh-ed25519@openssh.com', args: 'ed25519-sk', name: 'milkflint_ed25519_sk' };
  }
}

interface KeyGuide {
  type: string;
  make: string;
  copy: string;
  test: string | undefined;
}

export function keyGuide(choice: KeyChoice, os: Os, hostname: string, port: string | undefined): KeyGuide {
  const { type, args, name } = keySpec(choice);
  const key = os === 'windows' ? `"$HOME\\.ssh\\${name}"` : `~/.ssh/${name}`;
  const copy =
    os === 'windows'
      ? `Get-Content "$HOME\\.ssh\\${name}.pub" | Set-Clipboard`
      : `${os === 'mac' ? 'pbcopy <' : 'cat'} ${key}.pub`;
  // Only put an address and a numeric port in a command someone may paste into a shell.
  const host = hostname.replace(/^\[([0-9a-f:.]+)\]$/i, '$1');
  const valid = /^[a-z0-9.:-]+$/i.test(host) && port !== undefined && /^\d{1,5}$/.test(port) && +port > 0 && +port <= 65535;
  const portFlag = port === '22' ? '' : ` -p ${port}`;
  return {
    type,
    make: `ssh-keygen -t ${args} -f ${key}`,
    copy,
    test: valid
      ? `ssh -F none -o IdentitiesOnly=yes -o PreferredAuthentications=publickey -i ${key}${portFlag} root@${host}`
      : undefined,
  };
}
