import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Picks a drive, or a folder on one: the mounted drives to choose from, then
// the folders in the one chosen (milkflint.storage folders), opened one at a
// time with a way back up. The value is the folder's path (/mnt/sda1/Films).
import { useQuery } from '@tanstack/react-query';
import { ArrowUpIcon, FolderIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { Button } from '@/components/ui/button';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { formatBytes } from '@/lib/format';
import { type Drive, driveOf, folderLabel, mountedDrives } from './model';
import { storageQueries } from './queries';

export function FolderPicker({
  id,
  drives,
  value,
  onChange,
  invalid,
}: {
  id: string;
  drives: readonly Drive[];
  value: string;
  onChange: (path: string) => void;
  invalid?: boolean | undefined;
}): ReactElement {
  const mounted = mountedDrives(drives);
  const drive = driveOf(value, mounted);
  const folders = useQuery({ ...storageQueries.folders(value), enabled: drive !== undefined });
  if (mounted.length === 0)
    return <p className="text-sm text-muted-foreground">{tx('storage', 'folderPicker.noDriveIsPluggedIn')}</p>;
  const mount = drive?.mount ?? null;
  const up = mount !== null && value !== mount ? value.slice(0, value.lastIndexOf('/')) : undefined;
  return (
    <div className="flex flex-col gap-2">
      <Select
        value={drive?.device ?? ''}
        onValueChange={(device) => {
          const d = mounted.find((x) => x.device === device);
          const m = d?.mount ?? null;
          if (m !== null) onChange(m);
        }}
      >
        <SelectTrigger id={id} aria-invalid={invalid === true ? true : undefined} className="w-full">
          <SelectValue placeholder={tx('storage', 'folderPicker.chooseADrive')} />
        </SelectTrigger>
        <SelectContent>
          {mounted.map((d) => (
            <SelectItem key={d.device} value={d.device}>
              {d.name} <span className="text-muted-foreground">· {formatBytes(d.size)}</span>
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
      {drive !== undefined && (
        <div className="rounded-lg border">
          <div className="flex min-h-9 items-center justify-between gap-2 border-b bg-muted/60 px-3 py-1.5">
            <span className="min-w-0 truncate text-sm font-medium" title={value}>
              {folderLabel(value, mounted)}
            </span>
            {up !== undefined && (
              <Button
                variant="ghost"
                size="sm"
                onClick={() => {
                  onChange(up);
                }}
              >
                <ArrowUpIcon /> {tx('storage', 'folderPicker.up')}
              </Button>
            )}
          </div>
          <ul className="max-h-56 overflow-y-auto py-1" aria-label={tx('storage', 'folderPicker.foldersInIt')}>
            {folders.isPending && (
              <li className="px-3 py-1.5 text-sm text-muted-foreground">{tx('storage', 'drives.askingTheRouter')}</li>
            )}
            {folders.isError && (
              <li className="px-3 py-1.5 text-sm text-destructive">
                <T ns="storage" k="folderPicker.couldntListItsFolders" values={{ message: folders.error.message }} />
              </li>
            )}
            {folders.data?.length === 0 && (
              <li className="px-3 py-1.5 text-sm text-muted-foreground">
                {tx('storage', 'folderPicker.noFoldersInItTheWholeOf')}
              </li>
            )}
            {folders.data?.map((name) => (
              <li key={name}>
                <button
                  type="button"
                  className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm hover:bg-muted focus-visible:bg-muted"
                  onClick={() => {
                    onChange(`${value}/${name}`);
                  }}
                >
                  <FolderIcon className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
                  <span className="min-w-0 truncate">{name}</span>
                </button>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}
