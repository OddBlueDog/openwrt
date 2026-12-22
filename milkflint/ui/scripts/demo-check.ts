// Lists anything in the demo's recording (ui/demo/recording.json) that could
// be private before it's published: public addresses, MACs that aren't the
// VM's made-up ones, e-mail addresses, keys and secrets. Each is printed with
// where it was found. Findings stop the demo build. A VM reaches the
// internet through this Mac, so its own address on the internet, or a
// lookup's answer, can end up in what it recorded.
//
//   node scripts/demo-check.ts
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const file = fileURLToPath(new URL('../demo/recording.json', import.meta.url));
const recording: unknown = JSON.parse(readFileSync(file, 'utf8'));

// addresses anyone may show: private, shared (CGNAT), loopback, link-local,
// documentation, multicast, and the public resolvers the UI offers
const SAFE_V4 = [
  /^10\./,
  /^192\.168\./,
  /^172\.(1[6-9]|2\d|3[01])\./,
  /^100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])\./,
  /^127\./,
  /^169\.254\./,
  /^0\./,
  /^255\./,
  /^22[4-9]\.|^23\d\./,
  /^192\.0\.2\.|^198\.51\.100\.|^203\.0\.113\./,
  // the test bench's and Network Quality's Vultr ping hosts (lon-gb, fra-de, nj-us)
  /^108\.61\.(196\.101|210\.117|149\.182)$/,
  /^(1\.1\.1\.[13]|1\.0\.0\.[13]|8\.8\.[48]\.[48]|9\.9\.9\.(9|10|11)|149\.112\.112\.(112|10|11)|208\.67\.(222|220)\.(222|220|123)|94\.140\.1[45]\.(14|15|140|141)|76\.76\.(2|10)\.\d+|185\.228\.16[89]\.\d+)$/,
];
const V4 = /\b(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)\b/g;
const MAC = /\b[0-9a-f]{2}(?::[0-9a-f]{2}){5}\b/gi;
const EMAIL = /\b[\w.+-]+@[\w-]+\.[\w.-]+\b/g;
const SECRET = /PRIVATE KEY|private_?key|password|passwd|psk|secret|token|auth_?key/i;
const KEY44 = /^[A-Za-z0-9+/]{42}[AEIMQUYcgkosw048]=$/;

const found = new Map<string, Set<string>>();
function note(kind: string, value: string, where: string): void {
  const k = `${kind}: ${value}`;
  const s = found.get(k) ?? new Set<string>();
  s.add(where);
  found.set(k, s);
}

function scanText(text: string, where: string): void {
  for (const ip of text.match(V4) ?? []) if (!SAFE_V4.some((r) => r.test(ip))) note('public IPv4', ip, where);
  for (const mac of text.match(MAC) ?? []) {
    const m = mac.toLowerCase();
    // the VM's: hwsim (02:00:00:...), QEMU's virtio (52:54:00:...) and user network (52:55:...), broadcast and zero
    if (!/^(02:00:00|52:54:00|52:55:|52:56:|00:00:00|ff:ff:ff|33:33:|01:00:5e)/.test(m)) note('MAC', m, where);
  }
  for (const mail of text.match(EMAIL) ?? []) if (!/@(example\.|localhost)/.test(mail)) note('e-mail', mail, where);
  if (/-----BEGIN .*KEY-----/.test(text)) note('embedded key', 'PEM', where);
  if (KEY44.test(text)) note('key-like value', `${text.slice(0, 6)}...`, where);
  // public IPv6 (2000::/3)
  for (const v6 of text.match(/\b[23][0-9a-f]{3}:[0-9a-f:]{4,}\b/gi) ?? [])
    if (!/^2001:db8:/i.test(v6)) note('public IPv6', v6, where);
}

function walk(v: unknown, where: string): void {
  if (typeof v === 'string') scanText(v, where);
  else if (Array.isArray(v))
    v.forEach((x, i) => {
      walk(x, `${where}[${String(i)}]`);
    });
  else if (v !== null && typeof v === 'object') {
    for (const [k, x] of Object.entries(v)) {
      const at = `${where}.${k}`;
      // a key can be an address too (a device's MAC, as host hints are keyed)
      scanText(k, at);
      // These exact settings are a switch and a file path, not passwords.
      if (at === '.uci.dropbear.main.PasswordAuth' && (x === 'on' || x === 'off')) continue;
      if (at === '.uci.luci.flash_keep.passwd' && x === '/etc/passwd') continue;
      if (
        k === 'key' &&
        (where.startsWith('.uci.wireless.') || where.startsWith('.calls.luci-rpc.getWirelessDevices')) &&
        x !== 'demo-wifi-only'
      )
        note('wireless key', k, at);
      if (SECRET.test(k) && typeof x === 'string' && x !== '' && !/^(0|1|none|sae|psk2?|sae-mixed)$/i.test(x))
        note('secret-named value', k, at);
      walk(x, at);
    }
  }
}

walk(recording, '');
// where: the call or config, without each sample's index, so one finding reads once
const short = (w: string): string => w.replace(/\.samples\[\d+\]/g, '').replace(/^\.calls\./, '');
for (const [what, wheres] of [...found.entries()].sort()) {
  const places = [...new Set([...wheres].map(short))];
  console.log(
    `${what}\n    ${places.slice(0, 4).join('\n    ')}${places.length > 4 ? `\n    (+${String(places.length - 4)} more)` : ''}`,
  );
}
if (found.size === 0) console.log('nothing found');
else process.exitCode = 1;
