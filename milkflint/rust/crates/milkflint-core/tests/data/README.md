# Test data

## musl-qsort-ties.txt

The order musl 1.2.5's `qsort_r` leaves tied entries in, which
`src/uc_sort.rs` must reproduce (ucode's `sort()` is musl's `qsort_r`). Each
line is one list: its length, its keys, `|`, then the entries' original
positions after sorting by key, highest first. Keys are drawn from small ranges
so most entries tie.

Written by `./oracle 80 150` (80 lists of up to 150 entries), built from this
harness and musl's `src/stdlib/qsort.c`, with an `atomic.h` holding
`#define a_ctz_l(x) __builtin_ctzl(x)` and an empty `weak_alias`:

```sh
clang -O1 -w -I. -o oracle oracle.c qsort.c
```

Bigger runs (`./oracle 400 500`, `./oracle 4 70000`) can be checked with
`MUSL_SORT_CASES=file:file cargo nextest run -p milkflint-core --run-ignored all uc_sort`.

```c
#include <stdio.h>
#include <stdlib.h>
typedef int (*cmpfun)(const void *, const void *, void *);
void __qsort_r(void *base, size_t nel, size_t width, cmpfun cmp, void *arg);
struct e { int key; int id; };
static int desc(const void *a, const void *b, void *arg) {
	(void)arg;
	return ((const struct e *)b)->key - ((const struct e *)a)->key;
}
static unsigned long long s = 0x9e3779b97f4a7c15ULL;
static unsigned next(void) { s = s * 6364136223846793005ULL + 1442695040888963407ULL; return (unsigned)(s >> 33); }
int main(int argc, char **argv) {
	int cases = argc > 1 ? atoi(argv[1]) : 300;
	int maxn = argc > 2 ? atoi(argv[2]) : 400;
	static struct e v[100000];
	for (int c = 0; c < cases; c++) {
		int n = next() % (maxn + 1);
		int range = 1 + next() % 8;
		for (int i = 0; i < n; i++) { v[i].key = next() % range; v[i].id = i; }
		printf("%d", n);
		for (int i = 0; i < n; i++) printf(" %d", v[i].key);
		printf(" |");
		__qsort_r(v, n, sizeof v[0], desc, 0);
		for (int i = 0; i < n; i++) printf(" %d", v[i].id);
		printf("\n");
	}
	return 0;
}
```
