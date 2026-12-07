// The shape of the demo's recording (demo/recording.json): what
// scripts/demo-record.ts keeps, scripts/demo-dress.ts dresses, and
// fake-router.ts answers from. Checked as it's read, like every reply the
// app gets from a router.
import { z } from 'zod';

/** One answer: [ubus status, data], or the JSON-RPC error the call got. */
export const replySchema = z.union([z.tuple([z.number()], z.unknown()), z.object({ error: z.number() })]);

export const sampleSchema = z.object({
  /** ms since the recording started */
  t: z.number(),
  r: replySchema,
});

/** One argument set of a call, and its answers in the order they came. */
export const entrySchema = z.object({
  params: z.unknown(),
  samples: z.array(sampleSchema).min(1),
});

/** A UCI section as uci get gives it. */
export const sectionSchema = z
  .object({
    '.type': z.string(),
    '.name': z.string(),
    '.anonymous': z.boolean().optional(),
    '.index': z.number().optional(),
  })
  .catchall(z.union([z.string(), z.array(z.string()), z.boolean(), z.number()]));

export const recordingSchema = z.object({
  /** epoch s */
  recordedAt: z.number(),
  /** each config: its sections by name */
  uci: z.record(z.string(), z.record(z.string(), sectionSchema)),
  /** each object.method: its argument sets */
  calls: z.record(z.string(), z.array(entrySchema)),
});

export type Reply = z.output<typeof replySchema>;
export type Sample = z.output<typeof sampleSchema>;
export type Entry = z.output<typeof entrySchema>;
export type Section = z.output<typeof sectionSchema>;
export type Recording = z.output<typeof recordingSchema>;
