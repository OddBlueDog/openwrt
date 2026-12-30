// milkflint/no-raw-text: words people read belong in src/locales, not in the
// code, so every language can have them (src/i18n/README.md). Reports:
//
// - text between JSX tags with a letter in it: <p>Saved</p>
// - a string with a letter given to an attribute people read or hear:
//   aria-label, title, placeholder, alt, label, description, hint...
//   (as "…", {'…'} or {`…`})
//
// Symbols, numbers and units ("·", "×", "%", "5 GHz") pass, as do the names
// in ALLOWED: product and protocol names said the same in every language.
// A deliberate exception takes an eslint-disable comment with its reason.

const LETTER = /\p{L}/u;

/** Words written the same in every language, as a whole text. */
const ALLOWED = new Set([
  'MilkFlint',
  'Wi-Fi',
  'Mbit/s',
  'MB',
  'DUID',
  'TCP',
  'UDP',
  'TTL',
  'MTU',
  'PID',
  'ssh -Q key',
  '0 4 * * * /sbin/reboot',
  'tc qdisc add dev root',
  'apk add arp-scan',
  'bbc.co.uk bbci.co.uk',
  'ip',
  '# milkflint-banip',
  'OpenWrt',
  'LuCI',
  'IPv4',
  'IPv6',
  'DNS',
  'DHCP',
  'NAT',
  'VPN',
  'WireGuard',
  'SSH',
  'HTTPS',
  'HTTP',
  'UPnP',
  'NAT-PMP',
  'SQM',
  'CAKE',
  'banIP',
  'AdGuard Home',
  'GHz',
  'MHz',
  'dBm',
  'ms',
  'MAC',
  'IP',
  'SSID',
  'ECN',
  'DSCP',
  'TWT',
  'OFDMA',
  'MU-MIMO',
  'RSS',
  'RPS',
  'GRO',
  'CPU',
  'RAM',
  'LAN',
  'WAN',
  'PPPoE',
  'VLAN',
  'ULA',
  'SLAAC',
  'DHCPv6',
  'NTP',
  'UTC',
  'QR',
  'ID',
  'apk',
  'uci',
]);

const ATTRIBUTES = new Set([
  'aria-label',
  'aria-description',
  'aria-roledescription',
  'aria-valuetext',
  'aria-placeholder',
  'title',
  'placeholder',
  'alt',
  'label',
  'description',
  'hint',
  'summary',
  'heading',
  'note',
  'warningTitle',
  'emptyText',
  'empty',
  'defaultOrder',
  'why',
  'submitLabel',
  'copyLabel',
  'fileLabel',
  'pausedHint',
  'backNote',
  'installing',
  'safety',
  'about',
  'caption',
]);

/** A text that's words someone reads: a letter in it, and not a name every language shares. */
function isWords(text) {
  const t = text.replace(/\s+/g, ' ').trim();
  if (t === '' || !LETTER.test(t)) return false;
  if (ALLOWED.has(t)) return false;
  // Literal config paths and sample input formats.
  if (/^\/etc\/config\/[a-z0-9_-]+$/.test(t)) return false;
  if (t === 'XXXX-XXXX' || t === 'example.org, news.example.com' || t === 'mac,ip,name 02:11:22:33:44:55,192.168.1.30,printer')
    return false;
  // a number with its unit, an identifier-like token (eth0, wg0, br-lan, 2.4)
  if (/^[\d.,\s]+[\p{L}/%]{1,6}$/u.test(t)) return false;
  if (/^[a-z0-9_.-]+$/.test(t) && /[\d_.-]/.test(t)) return false;
  return true;
}

function stringOf(node) {
  if (node === null || node === undefined) return undefined;
  if (node.type === 'Literal' && typeof node.value === 'string') return node.value;
  if (node.type === 'TemplateLiteral') return node.quasis.map((q) => q.value.cooked ?? '').join(' ');
  if (node.type === 'JSXExpressionContainer') return stringOf(node.expression);
  return undefined;
}

const noRawText = {
  meta: {
    type: 'problem',
    docs: { description: 'Words people read come from src/locales (useT, <T>), not the code' },
    schema: [],
    messages: {
      text: 'Text people read goes in src/locales/en and comes from useT/<T>: "{{text}}"',
      attribute: '{{name}} is read by people: its text goes in src/locales/en ("{{text}}")',
    },
  },
  create(context) {
    const short = (s) => (s.length > 40 ? `${s.slice(0, 37)}…` : s).replace(/\s+/g, ' ').trim();
    return {
      JSXText(node) {
        if (isWords(node.value)) context.report({ node, messageId: 'text', data: { text: short(node.value) } });
      },
      JSXExpressionContainer(node) {
        // {'…'} or {`…`} as a child: the same as text
        if (node.parent?.type !== 'JSXElement' && node.parent?.type !== 'JSXFragment') return;
        const s = stringOf(node.expression);
        if (s !== undefined && isWords(s)) context.report({ node, messageId: 'text', data: { text: short(s) } });
      },
      JSXAttribute(node) {
        const name = node.name.type === 'JSXIdentifier' ? node.name.name : undefined;
        if (name === undefined || !ATTRIBUTES.has(name)) return;
        const s = stringOf(node.value);
        if (s !== undefined && isWords(s)) context.report({ node, messageId: 'attribute', data: { name, text: short(s) } });
      },
    };
  },
};

export default { rules: { 'no-raw-text': noRawText } };
