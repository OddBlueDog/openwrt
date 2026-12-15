// SSH keys on Router access (src/features/admin-password/ssh/keys.ts):
// authorized_keys lines read as Dropbear reads them, each key's type,
// size, name and the fingerprint ssh-keygen -l prints, how well each suits
// signing in here (a suggestion: any public key can be added, and the ones
// already there stay), and the file's edits (lines it doesn't know kept as
// they are). The keys here are throwaway ones made for this test.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  addKeys,
  dropbearCurves,
  keyLabel,
  keysOf,
  parseKey,
  preferredCurves,
  removeKey,
  signsIn,
} from '@/features/admin-password/ssh/keys';
import { EC, ED, P384, P521, PQ, RSA1024, SK } from './ssh-key-fixtures.ts';

const curves = [256, 384, 521] as const;

const RSA =
  'ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABgQCxHkUVrC+Iwv9TGfQbkBEiPGT0GV1arvTY2FSocW8pU1WDrA/1XZDRuggUZMuBE0FE7UDg2SkaGbcG1RHXM+vcQJntDbxqH6LTUHzuKr3D1GtRkaTKVEMsgKOKhXLLsy2IQ3WHGeJ/NewjBsXD5bVK82dpnN/YHE+8wSEeWEhSa/TuNA48OnWURUp1MuTRhR9UxO+PAJGj9XQrK+6fdHL3hu5INONRgWTnZUUW7Y2EgkQO4vzrIPy1PhEae/GMSHADc5bBE6j6zp95S9akXzKmmvZG95EgpIkuhUWjQPFa0b/xGgZ15A8B3TEvYDF9WVMzgqr2AinWjn0zEiUAWZNRFosJARkC0sVHp9Hc9weG5VGiRKSFom/DTyVdrqfzhcrilmM+9BHIUMCoGwnWcqZgBgX31FX1rt/Ez+Dzl5/i4SGntstFPenWLj1GNfMgfgG7viP5pVRMi8xJ55uqIvYFj09+6T/cJ+uBtwZDPmnbz/Q0TxqppnlPDMeziKobops= old-rsa';

test('an Ed25519 key: its type, name and SHA-256 fingerprint as ssh-keygen -l prints it', () => {
  const k = parseKey(ED, curves);
  assert.equal(k?.kind, 'ed25519');
  assert.equal(k.comment, 'laptop@example');
  assert.equal(k.fingerprint, 'SHA256:q1d8QJC72rqWrrhVYexlUbuOtPntwV6e+QFs4h9PcA0');
  assert.equal(k.options, undefined);
  assert.equal(k.fit, 'review');
  assert.match(k.note ?? '', /Ed25519 still works.*P-384 or P-521/);
  assert.equal(signsIn(k), true);
});

test('Ed25519 on a security key, and RSA with its size', () => {
  const sk = parseKey(SK);
  assert.equal(sk?.kind, 'ed25519-sk');
  assert.equal(sk.fingerprint, 'SHA256:nX0hpi5mKbTIJ10yBq5/sLQhiI1Y0RBAqN0drDdgJWs');
  assert.equal(sk.fit, 'review');
  assert.match(sk.note ?? '', /hardware protection/);
  assert.equal(signsIn(sk), true);
  const rsa = parseKey(RSA);
  assert.equal(rsa?.kind, 'rsa');
  assert.equal(rsa.bits, 3072);
  assert.equal(rsa.fingerprint, 'SHA256:SpgXGxlXqFnFKt7ZIBzbFUFoRhsC8uyx7Qt0q/H9xIQ');
  assert.equal(rsa.fit, 'works');
  assert.equal(rsa.note, undefined);
});

test('P-256 gets advice, short RSA is weak, and an unsupported key is excluded from lockout checks', () => {
  const ec = parseKey(EC, curves);
  assert.equal(ec?.kind, 'ecdsa');
  assert.equal(ec.fingerprint, 'SHA256:L8cqOBRWDJqvsJ0mbtbiK7H1iQbZyb57jhmSqjv7Yv8');
  assert.equal(ec.fit, 'review');
  assert.equal(ec.curve, 256);
  assert.equal(keyLabel(ec), 'ECDSA P-256');
  assert.match(ec.note ?? '', /P-256 still works/);
  assert.equal(signsIn(ec), true);
  const small = parseKey(RSA1024);
  assert.equal(small?.bits, 1024);
  assert.equal(small.fit, 'weak');
  assert.match(small.note ?? '', /2048-bit/);
  assert.equal(signsIn(small), true);
  const pq = parseKey(PQ);
  assert.equal(pq?.kind, 'mldsa');
  assert.equal(pq.fit, 'unsupported');
  assert.equal(signsIn(pq), false);
  assert.match(pq.note ?? '', /post-quantum/i);
});

test('options before the key, with a quoted comma and space in them', () => {
  const k = parseKey(`from="10.0.0.0/8,192.168.1.0/24",command="echo hi there" ${ED}`);
  assert.equal(k?.kind, 'ed25519');
  assert.equal(k.options, 'from="10.0.0.0/8,192.168.1.0/24",command="echo hi there"');
  assert.equal(k.comment, 'laptop@example');
});

test('not a key: a comment, a blank, garbage, a type its base64 doesn’t name', () => {
  assert.equal(parseKey('# a comment'), undefined);
  assert.equal(parseKey('   '), undefined);
  assert.equal(parseKey('hello world'), undefined);
  assert.equal(parseKey('ssh-ed25519 !!!notbase64'), undefined);
  // an Ed25519 key's base64 under the RSA type name
  assert.equal(parseKey(ED.replace('ssh-ed25519', 'ssh-rsa')), undefined);
});

test('the file’s keys, and the lines it doesn’t know kept when one is removed', () => {
  const file = `# keys\n${ED}\nsomething odd\n\n${RSA}\n`;
  assert.deepEqual(
    keysOf(file).map((k) => k.kind),
    ['ed25519', 'rsa'],
  );
  assert.equal(removeKey(file, ED), `# keys\nsomething odd\n\n${RSA}\n`);
});

test('adding: any public key, one or more pasted, a note for one that’s weak or can’t sign in yet', () => {
  const ed = addKeys('', ED, curves);
  assert.equal(ed.text, `${ED}\n`);
  assert.match(ed.notes[0] ?? '', /Ed25519 still works/);
  const many = addKeys(ED, `${SK}\n\n${RSA}\n`, curves);
  assert.equal(many.text, `${ED}\n${SK}\n${RSA}\n`);
  assert.equal(many.added, 2);
  assert.equal(many.notes.length, 1);
  assert.match(addKeys('', EC, curves).notes?.[0] ?? '', /P-256 still works/);
  const weak = addKeys('', `${RSA1024}\n${PQ}`);
  assert.equal(weak.added, 2);
  assert.equal(weak.notes.length, 2);
  // refused only when it isn't a public key, or is one already there
  assert.match(addKeys(`${ED}\n`, ED).error ?? '', /already/);
  // the same key under another name is the same key
  assert.match(addKeys(`${ED}\n`, ED.replace('laptop@example', 'other')).error ?? '', /already/);
  assert.match(addKeys('', 'not a key').error ?? '', /public key/);
  assert.match(
    addKeys('', '-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk=\n-----END OPENSSH PRIVATE KEY-----').error ?? '',
    /a private key/,
  );
  assert.equal(addKeys('', '  ').added, 0);
});

test('read only the ECDSA size list, including the help text on older routers', () => {
  assert.deepEqual(
    dropbearCurves('Usage: dropbearkey\n           ECDSA has sizes 256 384 \r\n           Ed25519 has a fixed size of 256 bits'),
    [256, 384],
  );
  assert.deepEqual(dropbearCurves('  ECDSA has sizes 256 384 521 \n'), curves);
  assert.deepEqual(dropbearCurves('ECDSA has sizes 256'), [256]);
  assert.equal(dropbearCurves('Ed25519 has a fixed size of 256 bits\n521'), undefined);
  assert.equal(dropbearCurves(''), undefined);
  assert.deepEqual(preferredCurves(curves), [384, 521]);
  assert.deepEqual(preferredCurves([256, 384]), [384]);
  assert.deepEqual(preferredCurves(undefined), []);
});

test('P-384 and P-521 have distinct labels and OpenSSH fingerprints and both work on the new build', () => {
  const text = `${P384}\n${P521}\n`;
  const keys = keysOf(text, curves);
  assert.deepEqual(keys.map(keyLabel), ['ECDSA P-384', 'ECDSA P-521']);
  assert.deepEqual(
    keys.map((k) => k.fingerprint),
    ['SHA256:zoGnukWFsrmpSHcNX6PzVWWs1VTC3Z09Fp1uaHWk/4s', 'SHA256:wqfIK3FJAgGPtYfOCcjaQA/7VFeVWfOf6YUOi1rBzF0'],
  );
  assert.ok(keys.every((k) => signsIn(k) && k.fit === 'recommended' && k.note === undefined));
  assert.deepEqual(addKeys('', text, curves), { text, added: 2, notes: [], preview: keys });
});

test('larger curves remain saved but cannot be the last way in on an older or unverified build', () => {
  const text = `${P384}\n${P521}\n`;
  const older = keysOf(text, [256, 384]);
  assert.deepEqual(
    older.map((k) => k.fit),
    ['recommended', 'unsupported'],
  );
  assert.deepEqual(older.filter(signsIn).map(keyLabel), ['ECDSA P-384']);
  assert.match(addKeys('', text, [256, 384]).notes?.[0] ?? '', /can’t use P-521/);
  assert.equal(addKeys('', text, [256]).text, text);
  assert.equal(keysOf(text, [256]).filter(signsIn).length, 0);
  assert.equal(keysOf(text, undefined).filter(signsIn).length, 0);
  assert.equal(parseKey(P521, undefined)?.fit, 'unverified');
  assert.doesNotMatch(parseKey(ED, [256, 384])?.note ?? '', /P-521/);
});

function wireKey(type: string, ...parts: (string | Uint8Array)[]): string {
  const fields = [type, ...parts].map((part) => {
    const value = Buffer.from(part);
    const length = Buffer.alloc(4);
    length.writeUInt32BE(value.length);
    return Buffer.concat([length, value]);
  });
  return `${type} ${Buffer.concat(fields).toString('base64')}`;
}

test('each key must include its fields, matching curve and correctly sized point', () => {
  const short = parseKey(wireKey('ssh-rsa', Buffer.from([1, 0, 1]), Buffer.alloc(64, 127)), curves);
  assert.equal(short?.fit, 'unsupported');
  assert.equal(signsIn(short), false);
  const type = 'ecdsa-sha2-nistp521';
  const point = Buffer.alloc(133);
  point[0] = 4;
  for (const bad of [
    wireKey(type),
    wireKey(type, 'nistp384', point),
    wireKey(type, 'nistp521', point.subarray(0, 97)),
    wireKey(type, 'nistp521', Buffer.alloc(133)),
    wireKey('ssh-ed25519', 'short'),
    wireKey('ssh-rsa'),
  ]) {
    assert.equal(parseKey(bad, curves), undefined);
    assert.equal(addKeys(ED, bad, curves).text, undefined);
    assert.equal(removeKey(`${bad}\n${ED}\n`, ED), `${bad}\n`);
  }
  const sk = wireKey('sk-ecdsa-sha2-nistp256@openssh.com', 'nistp256', point.subarray(0, 65), 'ssh:');
  const hardware = parseKey(sk, curves);
  assert.equal(hardware?.kind, 'ecdsa-sk');
  assert.equal(hardware.fit, 'review');
  assert.equal(hardware.curve, 256);
  assert.equal(signsIn(hardware), true);
  const dsa = parseKey(wireKey('ssh-dss', 'p', 'q', 'g', 'y'), curves);
  assert.equal(dsa?.fit, 'unsupported');
  assert.equal(signsIn(dsa), false);
});
