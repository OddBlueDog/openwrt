import { BenchError, report } from './api';
import type { RunRecord } from './member';

// The router limits the whole line to 32 KiB, including the member, the
// number and the spaces it puts around values. Count UTF-8 bytes and leave
// room even for records made up of lots of small numbers.
const BATCH_BYTES = 20 * 1024;
const encoder = new TextEncoder();

function batchSize(records: RunRecord[]): number {
  let bytes = 0;
  let count = 0;
  for (const record of records) {
    bytes += encoder.encode(JSON.stringify(record)).length + 1;
    if (count > 0 && bytes > BATCH_BYTES) break;
    count++;
  }
  return count;
}

/** One run's reports. A slow reply for the last run cannot hold up or
 * change the next one's sequence numbers. */
export class Reports {
  private readonly run: string;
  private seq: number;
  private readonly records: RunRecord[] = [];
  private sending = false;
  private sent = 0;

  constructor(run: string, next: number) {
    this.run = run;
    this.seq = next;
  }

  record = (record: RunRecord): void => {
    this.records.push(record);
  };

  async flush(session: string | undefined): Promise<void> {
    if (this.sending || session === undefined || this.records.length === 0) return;
    this.sending = true;
    try {
      while (this.records.length > 0) {
        // A lost reply may mean the router has these records. Retry the
        // exact batch before giving later records a number of their own.
        if (this.sent === 0) this.sent = batchSize(this.records);
        try {
          await report(session, this.run, this.seq, this.records.slice(0, this.sent));
        } catch (err) {
          if (!(err instanceof BenchError) || err.message === 'not a member') return;
          if (err.message === 'the report is too long') {
            // A definite refusal. Split it, or skip just the one record
            // that won't fit even on its own.
            if (this.sent === 1) this.records.shift();
            this.sent = Math.floor(this.sent / 2);
            continue;
          }
          // The run is over, gone, or full.
          this.records.length = 0;
          this.sent = 0;
          return;
        }
        this.records.splice(0, this.sent);
        this.sent = 0;
        this.seq++;
      }
    } finally {
      this.sending = false;
    }
  }
}
