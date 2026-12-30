"""Rebuild the offline MAC prefix list from IEEE's public CSV downloads.

Download oui/oui.csv, oui28/mam.csv, oui36/oui36.csv and iab/iab.csv from
https://standards-oui.ieee.org/ into one folder. Run this script with that
folder as its argument. Neither a UI build nor the router needs the CSVs.

Debian records IEEE's statement on redistributing these four public lists at
https://sources.debian.org/src/ieee-data/20240722/debian/copyright
"""

import csv
import gzip
from pathlib import Path
import re
import sys

vendors = {}
for name, length in [('oui', 6), ('mam', 7), ('oui36', 9), ('iab', 9)]:
    with (Path(sys.argv[1]) / f'{name}.csv').open(encoding='utf-8-sig', newline='') as source:
        for row in csv.DictReader(source):
            prefix = row['Assignment'].strip().upper()
            if len(prefix) != length or not re.fullmatch('[0-9A-F]+', prefix):
                raise ValueError(f'Unexpected assignment in {name}: {prefix}')
            vendor = ' '.join(row['Organization Name'].split())
            if int(prefix[:2], 16) & 3 or vendor.lower() in ('', 'private', 'ieee registration authority'):
                continue
            # A few older prefixes have more than one registered owner.
            if vendors.setdefault(prefix, vendor) != vendor:
                vendors[prefix] = None

out = Path(__file__).resolve().parents[1] / 'src/lib/mac-vendors.gz'
with out.open('wb') as file, gzip.GzipFile(filename='', mode='wb', fileobj=file, mtime=0) as dest:
    for prefix, vendor in sorted(vendors.items()):
        if vendor:
            dest.write(f'{prefix}\t{vendor}\n'.encode())
