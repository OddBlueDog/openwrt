import { tx } from '@/i18n/core';
// Router access's password form: a new password of at least 8 characters,
// typed twice.
import { z } from 'zod';

export const passwordFormSchema = z
  .object({
    pw: z.string().min(8, { error: () => tx('admin-password', 'password.new.tooShort') }),
    again: z.string(),
  })
  .superRefine((f, ctx) => {
    if (f.again !== f.pw)
      ctx.addIssue({ code: 'custom', path: ['again'], message: tx('admin-password', 'password.again.mismatch') });
  });

export type PasswordForm = z.infer<typeof passwordFormSchema>;

export const EMPTY_PASSWORD: PasswordForm = { pw: '', again: '' };
