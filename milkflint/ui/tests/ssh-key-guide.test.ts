import assert from 'node:assert/strict';
import { test } from 'node:test';
import { keyGuide, keySelection } from '@/features/admin-password/ssh/key-guide';

test('the selected curve follows the installed firmware, including after a refresh', () => {
  const both = keySelection([256, 384, 521], '384');
  assert.deepEqual(
    both.options.map((o) => o.value),
    ['384', '521', 'security'],
  );
  assert.match(both.placeholder, /ecdsa-sha2-nistp384 /);
  const older = keySelection([256, 384], '521');
  assert.equal(older.choice, '384');
  assert.doesNotMatch(older.placeholder, /521/);
  assert.equal(keySelection([521], '384').choice, '521');
  for (const curves of [undefined, [], [256]] as const) {
    const fallback = keySelection(curves, '521');
    assert.equal(fallback.choice, 'rsa');
    assert.match(fallback.placeholder, /ssh-rsa /);
    assert.match(keyGuide(fallback.choice, 'linux', 'router.lan', '22').make, /-t rsa -b 4096/);
  }
});

test('P-384 and P-521 examples, copy and sign-in commands use the same file for each OS', () => {
  for (const c of ['384', '521'] as const) {
    const selection = keySelection([256, 384, 521], c);
    for (const os of ['mac', 'windows', 'linux'] as const) {
      const guide = keyGuide(selection.choice, os, 'router.lan', '2222');
      assert.equal(guide.type, `ecdsa-sha2-nistp${c}`);
      assert.ok(selection.placeholder.includes(guide.type));
      const key = os === 'windows' ? `"$HOME\\.ssh\\milkflint_p${c}"` : `~/.ssh/milkflint_p${c}`;
      assert.equal(guide.make, `ssh-keygen -t ecdsa -b ${c} -f ${key}`);
      assert.equal(
        guide.copy,
        os === 'windows'
          ? `Get-Content "$HOME\\.ssh\\milkflint_p${c}.pub" | Set-Clipboard`
          : `${os === 'mac' ? 'pbcopy <' : 'cat'} ${key}.pub`,
      );
      const command = guide.test ?? '';
      assert.ok(command.endsWith(` -i ${key} -p 2222 root@router.lan`));
      assert.match(command, /IdentitiesOnly=yes.*PreferredAuthentications=publickey/);
    }
  }
});

test('hardware keys have their own example and commands, without reusing the selected software key', () => {
  const selection = keySelection([256, 384, 521], 'security');
  const guide = keyGuide(selection.choice, 'mac', '[fd00::1]', '22');
  assert.match(selection.placeholder, /sk-ssh-ed25519@openssh.com /);
  assert.equal(guide.make, 'ssh-keygen -t ed25519-sk -f ~/.ssh/milkflint_ed25519_sk');
  assert.equal(guide.copy, 'pbcopy < ~/.ssh/milkflint_ed25519_sk.pub');
  assert.match(guide.test ?? '', /milkflint_ed25519_sk root@fd00::1$/);
});

test('no sign-in command for a disabled server or an invalid hostname or port', () => {
  for (const port of [undefined, '0', '65536', '22 extra']) {
    assert.equal(keyGuide('384', 'mac', 'router.lan', port).test, undefined);
  }
  assert.equal(keyGuide('521', 'windows', 'bad host', '22').test, undefined);
});
