// How the Logs page colours a line: red for errors, amber for warnings.
// Oops as a word: every boot prints lines about ramoops, the memory that
// keeps a crash's last lines, and they aren't errors.

export function severity(line: string): 'error' | 'warning' | undefined {
  if (/\.(err|crit|alert|emerg)\b|\berror\b|\bfailed\b|BUG:|\bOops\b|Kernel panic/i.test(line)) return 'error';
  if (/\.warn\b|\bwarning\b|WARNING:|RADAR-DETECTED/i.test(line)) return 'warning';
  return undefined;
}
