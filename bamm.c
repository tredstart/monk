#define _GNU_SOURCE
#include "bamm.h"

#include <errno.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#ifdef BAMM_PROFILE
#include <elf.h>
#include <link.h>
#endif

int bamm_argc = 0;
char **bamm_argv = NULL;

enum {
    BAMM_KIND_RAW = 0,
    BAMM_KIND_OWNER = 1,
    BAMM_KIND_STACK = 2,
    BAMM_KIND_STATIC = 3
};

enum {
    BAMM_ARENA_MAIN = 0,
    BAMM_ARENA_NAMED = 1,
    BAMM_ARENA_STORAGE = 2
};

enum {
    BAMM_CTX_ARENA = 0,
    BAMM_CTX_SUBARENA = 1,
    BAMM_CTX_USING = 2
};

#define BAMM_ARENA_RESERVE (UINT64_C(16) << 20)
#define BAMM_COMMIT_BATCH (UINT64_C(64) << 10)

typedef struct bamm_scope bamm_scope;
typedef struct bamm_entry_chunk bamm_entry_chunk;

typedef struct bamm_arena {
    bamm_arena_id id;
    int kind;
    int destroying;
    char name[48];
    uint8_t *base;
    size_t reserve;
    size_t committed;
    size_t used;
    size_t max_align;
    bamm_handle owner;
    struct bamm_arena **scope_link, *scope_next;
    bamm_entry_chunk **entry_chunks;
    size_t entry_chunk_cap;
    size_t entry_count;
    bamm_scope *root_scope;
    bamm_scope *scope;
    bamm_scope *parent_scope;
    struct bamm_arena *child_prev;
    struct bamm_arena *child_next;
} bamm_arena;

// Layout is shared with QBE-generated stack/static entries (88 bytes, align 8).
struct bamm_handle_entry {
    uint8_t *base;
    size_t size;
    uint64_t serial;
    bamm_arena *region;
    uint8_t alive;
    uint8_t kind;
    uint8_t pad[2];
    uint32_t profile_site; // In the existing padding of the 88-byte entry.
    bamm_scope *scope;
    uint64_t scope_gen;
    bamm_arena *storage;
    size_t align;
    union {
        bamm_arena **cleanup; // For local entries only.
        size_t index; // Arena entry stack position.
    };
    uint64_t trace_gen;
};

#define BAMM_ENTRY_CHUNK 1024

struct bamm_entry_chunk {
    bamm_entry_chunk *all_next;
    bamm_entry_chunk *free_next;
    bamm_handle_entry entries[BAMM_ENTRY_CHUNK];
};

struct bamm_scope {
    bamm_scope *free_next;
    bamm_scope *parent;
    bamm_arena *arena;
    uint64_t active_gen;
    size_t live_handles;
    size_t live_bytes;
    bamm_arena *child_arenas;
#ifdef BAMM_PROFILE
    struct profile_counts *profile;
#endif
};

#define BAMM_SCOPE_CHUNK 256

typedef struct bamm_scope_chunk {
    struct bamm_scope_chunk *all_next;
    bamm_scope scopes[BAMM_SCOPE_CHUNK];
} bamm_scope_chunk;

typedef struct bamm_arena_slot {
    bamm_arena *arena;
    uint32_t generation;
    uint32_t next_free;
    uint8_t alive;
    uint8_t pad[3];
} bamm_arena_slot;

typedef struct bamm_context {
    uint8_t kind;
    uint8_t pad[7];
    bamm_arena *arena;
    bamm_arena_id id;
    bamm_handle owner;
    size_t ckpt_used;
    size_t ckpt_entries;
    uint64_t ckpt_serial;
    bamm_scope *scope;
} bamm_context;

typedef struct bamm_state {
    int initialized;
    int poison;
    size_t page_size;

    bamm_entry_chunk *entry_chunks;
    bamm_entry_chunk *free_entry_chunks;
    bamm_scope_chunk *scope_chunks;
    bamm_scope *free_scopes;
    bamm_scope *retired;
    size_t live_handles;
    size_t live_handle_bytes;

    bamm_arena_slot *arena_slots;
    size_t arena_cap;
    uint32_t arena_high;
    uint32_t arena_free_head;
    size_t live_arenas;
    size_t live_storage_arenas;

    bamm_context *contexts;
    size_t context_cap;
    size_t context_len;

    bamm_arena *main_arena;
    bamm_arena_id main_id;

    size_t live_arena_bytes;
    size_t live_committed_bytes;
    size_t live_meta_bytes;
} bamm_state;

static bamm_state g;
// Runtime restarts must not recycle a generation or a handle serial.
static uint64_t last_serial, last_scope_gen;

#ifdef BAMM_TEST
// Count visits instead of using wall-clock thresholds for checkpoint tests.
size_t bamm_test_entry_visits, bamm_test_arena_destroys;
#endif

#ifdef BAMM_PROFILE
typedef struct bamm_profile_site {
    uintptr_t site;
    size_t live_handles;
    size_t live_bytes;
    size_t peak_handles;
    size_t peak_bytes;
    size_t allocs;
    size_t total_bytes;
} bamm_profile_site;

// Group live allocations by scope and site. No profile record refers
// to an entry slot, which can be reused as soon as the scope closes.
typedef struct profile_counts {
    struct profile_counts *next;
    uint32_t site;
    size_t handles, bytes;
} profile_counts;

typedef struct bamm_profile {
    bamm_profile_site *sites;
    size_t site_len;
    size_t site_cap;
    size_t live_handles;
    size_t live_bytes;
    size_t peak_handles;
    size_t peak_bytes;
    size_t allocs;
    size_t total_bytes;
} bamm_profile;

typedef struct bamm_elf {
    uint8_t *data;
    size_t size;
    Elf64_Sym *syms;
    size_t n_syms;
    const char *strs;
    size_t str_size;
    uintptr_t bias;
} bamm_elf;

static bamm_profile p;
static bamm_elf elf_syms;

#endif

#define BAMM_ASSERT(cond, msg)                                                 \
    do {                                                                       \
        if (!(cond)) bamm_panic("assert failed: %s", msg);                    \
    } while (0)

static _Noreturn void bamm_panic(const char *fmt, ...) {
    va_list ap;
    fputs("bamm: ", stderr);
    va_start(ap, fmt);
    vfprintf(stderr, fmt, ap);
    va_end(ap);
    fputc('\n', stderr);
    fflush(stderr);
    abort();
}

static void require_init(void) {
    if (!g.initialized) bamm_panic("runtime is not initialized");
}

static size_t checked_add(size_t a, size_t b) {
    if (a > SIZE_MAX - b) bamm_panic("size overflow");
    return a + b;
}

static size_t checked_mul(size_t a, size_t b) {
    if (a != 0 && b > SIZE_MAX / a) bamm_panic("size overflow");
    return a * b;
}

static size_t check_align(size_t align) {
    if (align == 0) return 1;
    if ((align & (align - 1)) != 0)
        bamm_panic("alignment is not a power of two");
    return align;
}

static size_t align_up_size(size_t v, size_t align) {
    if (align <= 1) return v;
    if ((align & (align - 1)) != 0)
        bamm_panic("alignment is not a power of two");
    if (v > SIZE_MAX - (align - 1)) bamm_panic("size overflow");
    return (v + (align - 1)) & ~(align - 1);
}

static uintptr_t align_up_ptr(uintptr_t p, size_t align) {
    if (align <= 1) return p;
    return (p + (align - 1)) & ~((uintptr_t)align - 1);
}

static int handle_none(bamm_handle h) {
    return h.entry == NULL;
}

static bamm_handle handle_make(bamm_handle_entry *e) {
    bamm_handle h = { e, e->serial };
    return h;
}

static bamm_arena_id arena_pack(uint32_t idx, uint32_t gen) {
    return ((bamm_arena_id)gen << 32) | (bamm_arena_id)idx;
}

static uint32_t arena_index(bamm_arena_id id) {
    return (uint32_t)(id & UINT64_C(0xffffffff));
}

static uint32_t arena_generation(bamm_arena_id id) {
    return (uint32_t)(id >> 32);
}

// --- system mappings --------------------------------------------------------

static void *sys_alloc(size_t size) {
    if (size == 0) size = 1;
    size_t n = align_up_size(size, g.page_size);
    void *p = mmap(NULL, n, PROT_READ | PROT_WRITE,
                   MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (p == MAP_FAILED) bamm_panic("out of memory");
    g.live_meta_bytes += n;
    return p;
}

static void sys_free(void *p, size_t size) {
    if (!p) return;
    if (size == 0) size = 1;
    size_t n = align_up_size(size, g.page_size);
    BAMM_ASSERT(g.live_meta_bytes >= n, "metadata accounting underflow");
    g.live_meta_bytes -= n;
    if (munmap(p, n) != 0) bamm_panic("munmap failed");
}

#ifdef BAMM_PROFILE
static size_t profile_site_index(uintptr_t site) {
    for (size_t i = 0; i < p.site_len; i++)
        if (p.sites[i].site == site) return i;
    if (p.site_len == p.site_cap) {
        size_t cap = p.site_cap ? p.site_cap * 2 : 32;
        bamm_profile_site *sites = realloc(p.sites, cap * sizeof *sites);
        if (!sites) bamm_panic("out of memory");
        memset(sites + p.site_len, 0,
               (cap - p.site_len) * sizeof *sites);
        p.sites = sites;
        p.site_cap = cap;
    }
    size_t idx = p.site_len++;
    p.sites[idx].site = site;
    return idx;
}

static profile_counts *profile_bucket(bamm_scope *scope, uint32_t site) {
    for (profile_counts *c = scope->profile; c; c = c->next)
        if (c->site == site) return c;
    profile_counts *c = calloc(1, sizeof *c);
    if (!c) bamm_panic("out of memory");
    c->site = site;
    c->next = scope->profile;
    scope->profile = c;
    return c;
}

static void bamm_profile_alloc(bamm_handle_entry *e, size_t size, void *site) {
    size_t idx = profile_site_index((uintptr_t)site);
    if (idx > UINT32_MAX) bamm_panic("too many profile sites");
    e->profile_site = (uint32_t)idx;
    profile_counts *c = profile_bucket(e->scope, e->profile_site);
    c->handles++;
    c->bytes += size;
    bamm_profile_site *s = &p.sites[idx];
    s->allocs++;
    s->total_bytes += size;
    s->live_handles++;
    s->live_bytes += size;
    if (s->live_handles > s->peak_handles) s->peak_handles = s->live_handles;
    if (s->live_bytes > s->peak_bytes) s->peak_bytes = s->live_bytes;
    p.allocs++;
    p.total_bytes += size;
    p.live_handles++;
    p.live_bytes += size;
    if (p.live_handles > p.peak_handles) p.peak_handles = p.live_handles;
    if (p.live_bytes > p.peak_bytes) p.peak_bytes = p.live_bytes;
}

static void profile_subtract(uint32_t site, size_t handles, size_t bytes) {
    bamm_profile_site *s = &p.sites[site];
    BAMM_ASSERT(s->live_handles >= handles && s->live_bytes >= bytes,
                "profile site accounting underflow");
    BAMM_ASSERT(p.live_handles >= handles && p.live_bytes >= bytes,
                "profile total accounting underflow");
    s->live_handles -= handles;
    s->live_bytes -= bytes;
    p.live_handles -= handles;
    p.live_bytes -= bytes;
}

static void profile_remove(bamm_handle_entry *e, bamm_scope *parent) {
    profile_counts *c = profile_bucket(e->scope, e->profile_site);
    BAMM_ASSERT(c->handles && c->bytes >= e->size, "profile scope underflow");
    c->handles--;
    c->bytes -= e->size;
    if (parent) {
        // Promotion changes ownership without changing live or peak totals.
        c = profile_bucket(parent, e->profile_site);
        c->handles++;
        c->bytes += e->size;
    } else {
        profile_subtract(e->profile_site, 1, e->size);
    }
}

static void profile_discard(bamm_scope *scope) {
    while (scope->profile) {
        profile_counts *c = scope->profile;
        scope->profile = c->next;
        profile_subtract(c->site, c->handles, c->bytes);
        free(c);
    }
}

static int profile_find_base(struct dl_phdr_info *info, size_t size,
                             void *data) {
    (void)size;
    if (info->dlpi_name == NULL || info->dlpi_name[0] == '\0') {
        *(uintptr_t *)data = (uintptr_t)info->dlpi_addr;
        return 1;
    }
    return 0;
}

static void profile_elf_free(void) {
    free(elf_syms.data);
    memset(&elf_syms, 0, sizeof elf_syms);
}

static void profile_elf_load(void) {
    memset(&elf_syms, 0, sizeof elf_syms);
    FILE *f = fopen("/proc/self/exe", "rb");
    if (!f) return;
    if (fseek(f, 0, SEEK_END) != 0) { fclose(f); return; }
    long end = ftell(f);
    if (end <= 0 || fseek(f, 0, SEEK_SET) != 0) { fclose(f); return; }
    uint8_t *data = malloc((size_t)end);
    if (!data) { fclose(f); return; }
    if (fread(data, 1, (size_t)end, f) != (size_t)end) {
        free(data);
        fclose(f);
        return;
    }
    fclose(f);
    if ((size_t)end < sizeof(Elf64_Ehdr)) { free(data); return; }
    Elf64_Ehdr *eh = (Elf64_Ehdr *)data;
    if (memcmp(eh->e_ident, ELFMAG, SELFMAG) != 0 ||
        eh->e_ident[EI_CLASS] != ELFCLASS64 ||
        eh->e_ident[EI_DATA] != ELFDATA2LSB || eh->e_shoff == 0 ||
        eh->e_shentsize < sizeof(Elf64_Shdr) || eh->e_shnum == 0) {
        free(data);
        return;
    }
    size_t sh_bytes = (size_t)eh->e_shnum * eh->e_shentsize;
    if (eh->e_shoff > (uint64_t)end ||
        sh_bytes > (size_t)end - (size_t)eh->e_shoff) {
        free(data);
        return;
    }
    Elf64_Shdr *sections = (Elf64_Shdr *)(data + eh->e_shoff);
    uintptr_t bias = 0;
    dl_iterate_phdr(profile_find_base, &bias);
    for (int pass = 0; pass < 2 && !elf_syms.syms; pass++) {
        uint32_t want = pass == 0 ? SHT_SYMTAB : SHT_DYNSYM;
        for (size_t i = 0; i < eh->e_shnum; i++) {
            Elf64_Shdr *sym_sh = &sections[i];
            if (sym_sh->sh_type != want || sym_sh->sh_entsize == 0 ||
                sym_sh->sh_link >= eh->e_shnum ||
                sym_sh->sh_size % sym_sh->sh_entsize != 0)
                continue;
            Elf64_Shdr *str_sh = &sections[sym_sh->sh_link];
            if (sym_sh->sh_offset > (uint64_t)end ||
                sym_sh->sh_size > (uint64_t)end - sym_sh->sh_offset ||
                str_sh->sh_offset > (uint64_t)end ||
                str_sh->sh_size > (uint64_t)end - str_sh->sh_offset ||
                str_sh->sh_size == 0)
                continue;
            elf_syms.syms = (Elf64_Sym *)(data + sym_sh->sh_offset);
            elf_syms.n_syms = sym_sh->sh_size / sym_sh->sh_entsize;
            elf_syms.strs = (const char *)(data + str_sh->sh_offset);
            elf_syms.str_size = str_sh->sh_size;
            break;
        }
    }
    if (!elf_syms.syms) { free(data); return; }
    elf_syms.data = data;
    elf_syms.size = (size_t)end;
    elf_syms.bias = bias;
}
static const char *profile_symbol_name(uintptr_t addr, uintptr_t *start) {
    if (!elf_syms.syms) return NULL;
    const char *best = NULL;
    uintptr_t best_val = 0;
    size_t best_size = 0;
    for (size_t i = 0; i < elf_syms.n_syms; i++) {
        Elf64_Sym *sym = &elf_syms.syms[i];
        if (sym->st_shndx == SHN_UNDEF ||
            ELF64_ST_TYPE(sym->st_info) != STT_FUNC || sym->st_name == 0 ||
            sym->st_name >= elf_syms.str_size)
            continue;
        const char *name = elf_syms.strs + sym->st_name;
        if (!*name ||
            !memchr(name, '\0', elf_syms.str_size - sym->st_name))
            continue;
        uintptr_t val = elf_syms.bias + (uintptr_t)sym->st_value;
        size_t size = (size_t)sym->st_size;
        int hit = size ? (addr >= val && addr - val < size) : addr == val;
        if (!hit) continue;
        if (!best || (size && (!best_size || size < best_size))) {
            best = name;
            best_val = val;
            best_size = size;
        }
    }
    if (best) *start = best_val;
    return best;
}

static void profile_describe(uintptr_t addr, char *buf, size_t cap) {
    uintptr_t start = 0;
    const char *name = profile_symbol_name(addr, &start);
    if (!name) {
        snprintf(buf, cap, "0x%lx", (unsigned long)addr);
        return;
    }
    uintptr_t off = addr - start;
    if (off)
        snprintf(buf, cap, "%s+0x%lx", name, (unsigned long)off);
    else
        snprintf(buf, cap, "%s", name);
}

static int profile_site_cmp(const void *a, const void *b) {
    const bamm_profile_site *x = a;
    const bamm_profile_site *y = b;
    if (x->live_bytes != y->live_bytes)
        return x->live_bytes < y->live_bytes ? 1 : -1;
    if (x->peak_bytes != y->peak_bytes)
        return x->peak_bytes < y->peak_bytes ? 1 : -1;
    if (x->total_bytes != y->total_bytes)
        return x->total_bytes < y->total_bytes ? 1 : -1;
    return x->site < y->site ? -1 : x->site > y->site ? 1 : 0;
}

static void bamm_profile_start(void) {
    memset(&p, 0, sizeof p);
}

static void bamm_profile_release(void) {
    free(p.sites);
    memset(&p, 0, sizeof p);
}
static void profile_write_tsv(FILE *out, const bamm_stats *st,
                              const bamm_profile_site *sites) {
    fprintf(out, "version\t1\n");
    fprintf(out,
            "totals\t%zu\t%zu\t%zu\t%zu\t%zu\t%zu\t%zu\t%zu\t%zu\t"
            "%zu\t%zu\t%zu\t%zu\n",
            p.live_handles, p.live_bytes, p.peak_handles, p.peak_bytes,
            p.allocs, p.total_bytes, st->committed_bytes, st->arena_bytes,
            st->internal_bytes, st->live_arenas, st->storage_arenas,
            st->open_contexts, st->orphan_storages);
    for (size_t i = 0; i < p.site_len; i++) {
        const bamm_profile_site *s = &sites[i];
        char name[256];
        profile_describe(s->site, name, sizeof name);
        fprintf(out, "site\t%lx\t%zu\t%zu\t%zu\t%zu\t%zu\t%zu\t%s\n",
                (unsigned long)s->site, s->live_handles, s->live_bytes,
                s->peak_handles, s->peak_bytes, s->allocs, s->total_bytes,
                name);
    }
}

static void profile_write_human(FILE *out, const bamm_stats *st,
                                const bamm_profile_site *sites) {
    size_t churn = p.total_bytes >= p.live_bytes
                       ? p.total_bytes - p.live_bytes : 0;
    size_t gap = p.peak_bytes >= p.live_bytes
                     ? p.peak_bytes - p.live_bytes : 0;
    size_t unused = st->committed_bytes >= p.live_bytes
                        ? st->committed_bytes - p.live_bytes : 0;
    fprintf(out, "bamm memory profile (compile-time BAMM_PROFILE)\n");
    fprintf(out, "  live: %zu B in %zu handles\n", p.live_bytes,
            p.live_handles);
    fprintf(out, "  peak: %zu B in %zu handles\n", p.peak_bytes,
            p.peak_handles);
    fprintf(out, "  allocated: %zu B in %zu allocations\n", p.total_bytes,
            p.allocs);
    fprintf(out,
            "  committed: %zu B, arena reserved: %zu B, metadata: %zu B\n",
            st->committed_bytes, st->arena_bytes, st->internal_bytes);
    fprintf(out,
            "  churn (allocated-live): %zu B, peak-live: %zu B, "
            "committed-live: %zu B\n",
            churn, gap, unused);
    fprintf(out, "  %-12s %-12s %-8s %-8s %-12s %s\n", "live_B", "peak_B",
            "live_h", "allocs", "total_B", "site");
    for (size_t i = 0; i < p.site_len; i++) {
        const bamm_profile_site *s = &sites[i];
        char name[256];
        profile_describe(s->site, name, sizeof name);
        fprintf(out, "  %-12zu %-12zu %-8zu %-8zu %-12zu %s\n",
                s->live_bytes, s->peak_bytes, s->live_handles, s->allocs,
                s->total_bytes, name);
    }
}

static void bamm_profile_report(void) {
    bamm_stats st;
    bamm_stats_get(&st);
    profile_elf_load();
    bamm_profile_site *sorted = NULL;
    if (p.site_len) {
        sorted = malloc(p.site_len * sizeof *sorted);
        if (sorted) {
            memcpy(sorted, p.sites, p.site_len * sizeof *sorted);
            qsort(sorted, p.site_len, sizeof *sorted, profile_site_cmp);
        }
    }
    const bamm_profile_site *sites = sorted ? sorted : p.sites;
    const char *path = getenv("BAMM_PROFILE_OUT");
    FILE *f = path && *path ? fopen(path, "w") : NULL;
    if (f) {
        profile_write_tsv(f, &st, sites);
        fclose(f);
    } else {
        if (path && *path)
            fprintf(stderr, "bamm profile: cannot write %s\n", path);
        profile_write_human(stderr, &st, sites);
    }
    free(sorted);
    profile_elf_free();
}

#endif

#ifdef BAMM_PROFILE
#define BAMM_SITE() __builtin_return_address(0)
#define BAMM_SITE_PARAM , void *site
#define BAMM_SITE_ARG(site) , (site)
#define BAMM_PROFILE_ALLOC(e, size, site) bamm_profile_alloc((e), (size), (site))
#define BAMM_PROFILE_FREE(e) profile_remove((e), NULL)
#define BAMM_PROFILE_PROMOTE(e, parent) profile_remove((e), (parent))
#define BAMM_PROFILE_START() bamm_profile_start()
#define BAMM_PROFILE_REPORT() bamm_profile_report()
#define BAMM_PROFILE_RELEASE() bamm_profile_release()
#else
#define BAMM_SITE_PARAM
#define BAMM_SITE_ARG(site)
#define BAMM_PROFILE_ALLOC(e, size, site) ((void)0)
#define BAMM_PROFILE_FREE(e) ((void)0)
#define BAMM_PROFILE_PROMOTE(e, parent) ((void)0)
#define BAMM_PROFILE_START() ((void)0)
#define BAMM_PROFILE_REPORT() ((void)0)
#define BAMM_PROFILE_RELEASE() ((void)0)
#endif

static uint8_t *arena_map(size_t reserve, size_t align, uintptr_t residue) {
    if (align <= g.page_size) {
        void *p = mmap(NULL, reserve, PROT_NONE,
                       MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (p == MAP_FAILED) bamm_panic("out of memory");
        return (uint8_t *)p;
    }
    size_t total = checked_add(reserve, align);
    void *raw = mmap(NULL, total, PROT_NONE,
                     MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (raw == MAP_FAILED) bamm_panic("out of memory");
    uintptr_t r = (uintptr_t)raw;
    uintptr_t off = (residue - (r % align)) & (align - 1);
    uintptr_t chosen = r + off;
    if (chosen > r && munmap((void *)r, (size_t)(chosen - r)) != 0)
        bamm_panic("munmap alignment prefix failed");
    uintptr_t end = r + total;
    uintptr_t chosen_end = chosen + reserve;
    if (chosen_end < end &&
        munmap((void *)chosen_end, (size_t)(end - chosen_end)) != 0)
        bamm_panic("munmap alignment suffix failed");
    return (uint8_t *)chosen;
}

static void arena_commit(bamm_arena *a, size_t need) {
    BAMM_ASSERT(need <= a->reserve, "commit past reservation");
    if (need <= a->committed) return;
    size_t batch = BAMM_COMMIT_BATCH;
    if (batch < g.page_size) batch = g.page_size;
    size_t target;
    if (need > SIZE_MAX - (batch - 1)) {
        target = a->reserve;
    } else {
        target = align_up_size(need, batch);
        if (target < need || target > a->reserve) target = a->reserve;
    }
    size_t delta = target - a->committed;
    if (mprotect(a->base + a->committed, delta,
                 PROT_READ | PROT_WRITE) != 0)
        bamm_panic("mprotect arena commit failed");
    a->committed = target;
    g.live_committed_bytes += delta;
}

static bamm_handle_entry *arena_entry_at(bamm_arena *a, size_t index);

static void arena_grow(bamm_arena *a, size_t needed) {
    size_t new_reserve = a->reserve;
    while (new_reserve < needed) {
        if (new_reserve > SIZE_MAX / 2) {
            new_reserve = align_up_size(needed, g.page_size);
            break;
        }
        new_reserve *= 2;
    }
    new_reserve = align_up_size(new_reserve, g.page_size);
    if (new_reserve < needed) bamm_panic("arena reservation overflow");

    size_t align = a->max_align > g.page_size ? a->max_align : g.page_size;
    uintptr_t residue =
        align > g.page_size ? ((uintptr_t)a->base % align) : 0;
    uint8_t *new_base = arena_map(new_reserve, align, residue);
    size_t copied_pages = align_up_size(a->used, g.page_size);
    if (copied_pages != 0) {
        if (mprotect(new_base, copied_pages, PROT_READ | PROT_WRITE) != 0)
            bamm_panic("mprotect arena grow failed");
        if (a->used != 0) memmove(new_base, a->base, a->used);
    }
    uint8_t *old_base = a->base;
    size_t old_reserve = a->reserve;
    size_t old_committed = a->committed;
    for (size_t i = 0; i < a->entry_count; i++) {
        bamm_handle_entry *e = arena_entry_at(a, i);
        size_t off = (size_t)((uintptr_t)e->base - (uintptr_t)old_base);
        e->base = new_base + off;
    }
    BAMM_ASSERT(g.live_arena_bytes >= old_reserve,
                "arena reservation accounting underflow");
    BAMM_ASSERT(g.live_committed_bytes >= old_committed,
                "committed accounting underflow");
    g.live_arena_bytes = g.live_arena_bytes - old_reserve + new_reserve;
    g.live_committed_bytes = g.live_committed_bytes - old_committed + copied_pages;
    a->base = new_base;
    a->reserve = new_reserve;
    a->committed = copied_pages;
    if (munmap(old_base, old_reserve) != 0)
        bamm_panic("munmap old arena failed");
}

static uint8_t *arena_bump(bamm_arena *a, size_t size, size_t align) {
    size_t want = size ? size : 1;
    if (align > a->max_align) a->max_align = align;
    for (;;) {
        uintptr_t base = (uintptr_t)a->base;
        uintptr_t raw = base + a->used;
        if (raw < base) bamm_panic("arena address overflow");
        uintptr_t p = align_up_ptr(raw, align);
        if (p < raw) bamm_panic("arena address overflow");
        size_t off = (size_t)(p - base);
        if (off > a->reserve || want > a->reserve - off) {
            arena_grow(a, checked_add(off, want));
            continue;
        }
        size_t next = off + want;
        arena_commit(a, align_up_size(next, g.page_size));
        a->used = next;
        return a->base + off;
    }
}

// --- handle entries and scope tokens ---------------------------------------

static void arena_destroy(bamm_arena *a);

static bamm_entry_chunk *entry_chunk_acquire(void) {
    bamm_entry_chunk *chunk = g.free_entry_chunks;
    if (chunk) {
        g.free_entry_chunks = chunk->free_next;
        chunk->free_next = NULL;
        return chunk;
    }
    chunk = sys_alloc(sizeof *chunk);
    memset(chunk, 0, sizeof *chunk);
    chunk->all_next = g.entry_chunks;
    g.entry_chunks = chunk;
    return chunk;
}

static bamm_handle_entry *arena_entry_at(bamm_arena *a, size_t index) {
#ifdef BAMM_TEST
    bamm_test_entry_visits++;
#endif
    BAMM_ASSERT(index < a->entry_count, "entry index out of range");
    size_t chunk_index = index / BAMM_ENTRY_CHUNK;
    BAMM_ASSERT(chunk_index < a->entry_chunk_cap && a->entry_chunks[chunk_index],
                "entry chunk missing");
    return &a->entry_chunks[chunk_index]->entries[index % BAMM_ENTRY_CHUNK];
}

static uint64_t next_serial(void) {
    uint64_t serial = ++last_serial;
    if (serial == 0) bamm_panic("handle serial overflow");
    return serial;
}

static void arena_entries_reserve(bamm_arena *a, size_t chunks) {
    if (chunks <= a->entry_chunk_cap) return;
    size_t new_cap = a->entry_chunk_cap ? a->entry_chunk_cap : 4;
    while (new_cap < chunks) new_cap = checked_mul(new_cap, 2);
    size_t new_bytes = checked_mul(new_cap, sizeof(bamm_entry_chunk *));
    bamm_entry_chunk **arr = sys_alloc(new_bytes);
    memset(arr, 0, new_bytes);
    if (a->entry_chunks) {
        memcpy(arr, a->entry_chunks,
               checked_mul(a->entry_chunk_cap, sizeof(bamm_entry_chunk *)));
        sys_free(a->entry_chunks,
                 checked_mul(a->entry_chunk_cap, sizeof(bamm_entry_chunk *)));
    }
    a->entry_chunks = arr;
    a->entry_chunk_cap = new_cap;
}

static bamm_handle_entry *entry_new_in(bamm_arena *a, bamm_scope *scope) {
    BAMM_ASSERT(scope && scope->active_gen != 0, "allocation in closed scope");
    size_t index = a->entry_count;
    size_t chunk_index = index / BAMM_ENTRY_CHUNK;
    if (chunk_index >= a->entry_chunk_cap)
        arena_entries_reserve(a, chunk_index + 1);
    if (!a->entry_chunks[chunk_index])
        a->entry_chunks[chunk_index] = entry_chunk_acquire();
    bamm_handle_entry *e =
        &a->entry_chunks[chunk_index]->entries[index % BAMM_ENTRY_CHUNK];
    a->entry_count++;
    memset(e, 0, sizeof *e);
    e->serial = next_serial();
    e->index = index;
    e->alive = 1;
    e->scope = scope;
    e->scope_gen = scope->active_gen;
    return e;
}

static int entry_is_local(const bamm_handle_entry *e) {
    return e->kind == BAMM_KIND_STACK || e->kind == BAMM_KIND_STATIC;
}

static void entry_free(bamm_handle_entry *e) {
    BAMM_ASSERT(e->alive, "releasing non-live handle entry");
    if (entry_is_local(e))
        bamm_panic("entry_free: stack/static handle entry is not runtime-owned");
    BAMM_PROFILE_FREE(e);
    size_t size = e->size;
    bamm_scope *scope = e->scope;
    BAMM_ASSERT(scope && scope->active_gen == e->scope_gen,
                "releasing entry with dead scope");
    BAMM_ASSERT(scope->live_handles > 0 && scope->live_bytes >= size,
                "scope handle accounting underflow");
    BAMM_ASSERT(g.live_handles > 0 && g.live_handle_bytes >= size,
                "handle accounting underflow");
    scope->live_handles--;
    scope->live_bytes -= size;
    g.live_handles--;
    g.live_handle_bytes -= size;
    e->alive = 0;
}

static void entry_chunks_free_all(void) {
    bamm_entry_chunk *chunk = g.entry_chunks;
    while (chunk) {
        bamm_entry_chunk *next = chunk->all_next;
        sys_free(chunk, sizeof *chunk);
        chunk = next;
    }
    g.entry_chunks = NULL;
    g.free_entry_chunks = NULL;
}

static void arena_entries_discard(bamm_arena *a, size_t keep) {
    BAMM_ASSERT(keep <= a->entry_count, "discard past entry stack");
    a->entry_count = keep;
}

static void entry_stack_destroy(bamm_arena *a) {
    for (size_t i = 0; i < a->entry_chunk_cap; i++) {
        bamm_entry_chunk *chunk = a->entry_chunks ? a->entry_chunks[i] : NULL;
        if (!chunk) continue;
        chunk->free_next = g.free_entry_chunks;
        g.free_entry_chunks = chunk;
    }
    if (a->entry_chunks) {
        sys_free(a->entry_chunks,
                 checked_mul(a->entry_chunk_cap, sizeof(bamm_entry_chunk *)));
    }
    a->entry_chunks = NULL;
    a->entry_chunk_cap = 0;
    a->entry_count = 0;
}

// A closed scope retains its token until all attached storage has been
// unmapped. While reclamation is pending, check the ownership chain too.
static int storage_is_live(const bamm_arena *a) {
    if (!g.retired || a->kind != BAMM_ARENA_STORAGE) return 1;
    for (const bamm_scope *s = a->parent_scope; s; s = s->parent)
        if (!s->active_gen) return 0;
    return 1;
}

static bamm_handle_entry *entry_of(bamm_handle h) {
    bamm_handle_entry *e = h.entry;
    if (!e || !e->alive || e->serial != h.serial) return NULL;
    if (!entry_is_local(e)) {
        if (!e->scope || e->scope->active_gen != e->scope_gen) return NULL;
        if (!storage_is_live(e->region)) return NULL;
    }
    return e;
}

static bamm_handle_entry *entry_required(bamm_handle h, const char *what) {
    bamm_handle_entry *e = entry_of(h);
    if (!e) bamm_panic("%s: dead or invalid handle", what);
    return e;
}

static bamm_scope *scope_acquire(void) {
    bamm_scope *s = g.free_scopes;
    if (s) {
        g.free_scopes = s->free_next;
        memset(s, 0, sizeof *s);
        return s;
    }
    bamm_scope_chunk *chunk = sys_alloc(sizeof *chunk);
    memset(chunk, 0, sizeof *chunk);
    chunk->all_next = g.scope_chunks;
    g.scope_chunks = chunk;
    for (size_t i = 0; i < BAMM_SCOPE_CHUNK; i++) {
        chunk->scopes[i].free_next = g.free_scopes;
        g.free_scopes = &chunk->scopes[i];
    }
    s = g.free_scopes;
    g.free_scopes = s->free_next;
    memset(s, 0, sizeof *s);
    return s;
}

static uint64_t next_scope_gen(void) {
    uint64_t gen = ++last_scope_gen;
    if (gen == 0) bamm_panic("scope generation overflow");
    return gen;
}

static bamm_scope *scope_create(bamm_arena *a, bamm_scope *parent) {
    bamm_scope *s = scope_acquire();
    s->parent = parent;
    s->arena = a;
    s->active_gen = next_scope_gen();
    return s;
}

static void scope_attach_arena(bamm_scope *scope, bamm_arena *a) {
    BAMM_ASSERT(!a->parent_scope, "arena already has a parent scope");
    a->parent_scope = scope;
    a->child_prev = NULL;
    a->child_next = scope->child_arenas;
    if (scope->child_arenas) scope->child_arenas->child_prev = a;
    scope->child_arenas = a;
}

static void scope_detach_arena(bamm_arena *a) {
    bamm_scope *scope = a->parent_scope;
    if (!scope) return;
    if (a->child_prev) {
        a->child_prev->child_next = a->child_next;
    } else {
        scope->child_arenas = a->child_next;
    }
    if (a->child_next) a->child_next->child_prev = a->child_prev;
    a->parent_scope = NULL;
    a->child_prev = NULL;
    a->child_next = NULL;
}

static void scope_release(bamm_scope *s) {
    BAMM_ASSERT(!s->active_gen, "releasing live scope");
    int pending = s->child_arenas != NULL;
#ifdef BAMM_PROFILE
    pending |= s->profile != NULL;
#endif
    // Detach the token from ancestors that can now be reused. Descendants
    // still see this token's zero generation until they are reclaimed.
    s->parent = NULL;
    s->arena = NULL;
    bamm_scope **list = pending ? &g.retired : &g.free_scopes;
    s->free_next = *list;
    *list = s;
}

static void scope_close_token(bamm_scope *s) {
    BAMM_ASSERT(s && s->active_gen != 0, "closing inactive scope");
    s->active_gen = 0;
    BAMM_ASSERT(g.live_handles >= s->live_handles &&
                    g.live_handle_bytes >= s->live_bytes,
                "scope accounting underflow");
    g.live_handles -= s->live_handles;
    g.live_handle_bytes -= s->live_bytes;
    s->live_handles = 0;
    s->live_bytes = 0;
}

// Pay for reclamation as new allocations are made. Destroying a child
// retires its own scope, so a deep storage tree never recurses on the C stack.
static void reclaim_one(void) {
    bamm_scope *s = g.retired;
    if (!s) return;
    g.retired = s->free_next;
#ifdef BAMM_PROFILE
    profile_discard(s);
#endif
    if (s->child_arenas) arena_destroy(s->child_arenas);
    scope_release(s);
}

static void reclaim_all(void) {
    while (g.retired) reclaim_one();
}

static void scope_chunks_free_all(void) {
    bamm_scope_chunk *chunk = g.scope_chunks;
    while (chunk) {
        bamm_scope_chunk *next = chunk->all_next;
        sys_free(chunk, sizeof *chunk);
        chunk = next;
    }
    g.scope_chunks = NULL;
    g.free_scopes = NULL;
}

// --- arena table and arena objects -----------------------------------------

static void arena_table_grow(void) {
    size_t new_cap = g.arena_cap ? checked_mul(g.arena_cap, 2) : 32;
    size_t old_bytes = checked_mul(g.arena_cap, sizeof(bamm_arena_slot));
    size_t new_bytes = checked_mul(new_cap, sizeof(bamm_arena_slot));
    bamm_arena_slot *tab = sys_alloc(new_bytes);
    if (g.arena_slots) {
        memcpy(tab, g.arena_slots,
               checked_mul(g.arena_high, sizeof(bamm_arena_slot)));
        sys_free(g.arena_slots, old_bytes);
    }
    g.arena_slots = tab;
    g.arena_cap = new_cap;
}

static bamm_arena_id arena_register(bamm_arena *a) {
    uint32_t idx;
    bamm_arena_slot *slot;
    if (g.arena_free_head != 0) {
        idx = g.arena_free_head;
        slot = &g.arena_slots[idx];
        g.arena_free_head = slot->next_free;
        uint32_t gen = slot->generation;
        if (gen == 0) gen = 1;
        memset(slot, 0, sizeof *slot);
        slot->generation = gen;
    } else {
        if (g.arena_high >= g.arena_cap) arena_table_grow();
        idx = g.arena_high++;
        slot = &g.arena_slots[idx];
        memset(slot, 0, sizeof *slot);
        slot->generation = 1;
    }
    slot->alive = 1;
    slot->arena = a;
    return arena_pack(idx, slot->generation);
}

static void arena_unregister(bamm_arena *a) {
    uint32_t idx = arena_index(a->id);
    uint32_t gen = arena_generation(a->id);
    bamm_arena_slot *slot = &g.arena_slots[idx];
    BAMM_ASSERT(slot->alive && slot->arena == a && slot->generation == gen,
                "arena slot mismatch");
    slot->alive = 0;
    slot->arena = NULL;
    uint32_t next_gen = gen + 1;
    if (next_gen == 0) next_gen = 1;
    slot->generation = next_gen;
    slot->next_free = g.arena_free_head;
    g.arena_free_head = idx;
}

static void copy_name(char *dst, size_t cap, const char *name) {
    if (!name) name = "arena";
    size_t i = 0;
    while (i + 1 < cap && name[i] != '\0') {
        dst[i] = name[i];
        i++;
    }
    dst[i] = '\0';
}

static bamm_arena *arena_new(int kind, const char *name,
                             bamm_scope *parent_scope) {
    reclaim_one();
    bamm_arena *a = sys_alloc(sizeof *a);
    memset(a, 0, sizeof *a);
    size_t reserve = kind == BAMM_ARENA_STORAGE
                         ? g.page_size
                         : align_up_size(BAMM_ARENA_RESERVE, g.page_size);
    a->kind = kind;
    a->owner = BAMM_HANDLE_NONE;
    copy_name(a->name, sizeof a->name, name);
    a->base = arena_map(reserve, g.page_size, 0);
    a->reserve = reserve;
    a->committed = 0;
    a->used = 0;
    a->max_align = 1;
    a->root_scope = scope_create(a, parent_scope);
    a->scope = a->root_scope;
    if (parent_scope) scope_attach_arena(parent_scope, a);
    a->id = arena_register(a);
    g.live_arenas++;
    g.live_arena_bytes += reserve;
    if (kind == BAMM_ARENA_STORAGE) g.live_storage_arenas++;
    return a;
}

static bamm_arena *arena_by_id(bamm_arena_id id) {
    uint32_t idx = arena_index(id);
    uint32_t gen = arena_generation(id);
    if (idx == 0 || idx >= g.arena_high || gen == 0) return NULL;
    bamm_arena_slot *slot = &g.arena_slots[idx];
    if (!slot->alive || slot->generation != gen || !slot->arena) return NULL;
    return storage_is_live(slot->arena) ? slot->arena : NULL;
}

static bamm_arena *arena_required(bamm_arena_id id, const char *what) {
    bamm_arena *a = arena_by_id(id);
    if (!a) bamm_panic("%s: dead or invalid arena", what);
    return a;
}

// --- context stack ----------------------------------------------------------

static void context_push(int kind, bamm_arena *arena, bamm_arena_id id,
                         bamm_handle owner) {
    if (g.context_len == g.context_cap) {
        size_t new_cap = g.context_cap ? checked_mul(g.context_cap, 2) : 32;
        size_t old_bytes = checked_mul(g.context_cap, sizeof(bamm_context));
        bamm_context *arr =
            sys_alloc(checked_mul(new_cap, sizeof(bamm_context)));
        if (g.contexts) {
            memcpy(arr, g.contexts,
                   checked_mul(g.context_len, sizeof(bamm_context)));
            sys_free(g.contexts, old_bytes);
        }
        g.contexts = arr;
        g.context_cap = new_cap;
    }
    bamm_context *c = &g.contexts[g.context_len++];
    memset(c, 0, sizeof *c);
    c->kind = (uint8_t)kind;
    c->arena = arena;
    c->id = id;
    c->owner = owner;
}

static void context_pop(void) {
    BAMM_ASSERT(g.context_len > 0, "context stack underflow");
    g.context_len--;
}

static bamm_context *context_top(void) {
    if (g.context_len == 0) return NULL;
    return &g.contexts[g.context_len - 1];
}

static bamm_arena *current_target(void) {
    if (g.context_len == 0) return g.main_arena;
    return g.contexts[g.context_len - 1].arena;
}

// --- handle allocation and invalidation ------------------------------------

static void invalidate_entry(bamm_handle_entry *e) {
    if (!e || !e->alive) return;
    bamm_arena *storage = e->storage;
    if (storage) {
        BAMM_ASSERT(storage->kind == BAMM_ARENA_STORAGE,
                    "tied arena is not storage");
        storage->owner = BAMM_HANDLE_NONE;
        e->storage = NULL;
    }
    if (entry_is_local(e)) {
        e->alive = 0;
    } else {
        entry_free(e);
    }
    if (storage) arena_destroy(storage);
}

static void unlink_storage(bamm_arena *a) {
    if (!a->scope_link) return;
    *a->scope_link = a->scope_next;
    if (a->scope_next) a->scope_next->scope_link = a->scope_link;
    a->scope_link = NULL;
    a->scope_next = NULL;
}

static void rehome_storage(bamm_arena *storage, bamm_scope *scope) {
    if (!storage || storage->parent_scope == scope) return;
    scope_detach_arena(storage);
    if (scope) scope_attach_arena(scope, storage);
    if (storage->root_scope) storage->root_scope->parent = scope;
}

static void arena_destroy(bamm_arena *a) {
    if (!a) return;
    if (a->destroying) return;
#ifdef BAMM_TEST
    bamm_test_arena_destroys++;
#endif
    a->destroying = 1;
    unlink_storage(a);
    scope_detach_arena(a);
    while (a->scope != a->root_scope) {
        bamm_scope *scope = a->scope;
        bamm_scope *parent = scope->parent;
        scope_close_token(scope);
        a->scope = parent;
        scope_release(scope);
    }
    if (a->root_scope) scope_close_token(a->root_scope);
    arena_entries_discard(a, 0);
    entry_stack_destroy(a);
    if (a->root_scope) {
        scope_release(a->root_scope);
        a->root_scope = NULL;
        a->scope = NULL;
    }
    BAMM_ASSERT(g.live_arena_bytes >= a->reserve,
                "arena reservation accounting underflow");
    BAMM_ASSERT(g.live_committed_bytes >= a->committed,
                "committed accounting underflow");
    g.live_arena_bytes -= a->reserve;
    g.live_committed_bytes -= a->committed;
    if (g.poison && a->used != 0) memset(a->base, 0xA5, a->used);
    if (munmap(a->base, a->reserve) != 0)
        bamm_panic("munmap arena failed");
    a->base = NULL;
    a->reserve = 0;
    a->committed = 0;
    a->used = 0;
    arena_unregister(a);
    BAMM_ASSERT(g.live_arenas > 0, "arena accounting underflow");
    g.live_arenas--;
    if (a->kind == BAMM_ARENA_STORAGE) {
        BAMM_ASSERT(g.live_storage_arenas > 0, "storage accounting underflow");
        g.live_storage_arenas--;
    }
    sys_free(a, sizeof *a);
}

static bamm_handle alloc_entry_in(bamm_arena *a, size_t size, size_t align,
                                  int kind BAMM_SITE_PARAM) {
    if (!a || a->destroying || !storage_is_live(a))
        bamm_panic("allocation in dead arena");
#ifdef BAMM_PROFILE
    // All retired site counts must be settled before measuring the next peak.
    reclaim_all();
#else
    reclaim_one();
#endif
    bamm_scope *scope = a->scope;
    if (!scope || scope->active_gen == 0)
        bamm_panic("allocation in closed scope");
    align = check_align(align);
    uint8_t *base = arena_bump(a, size, align);
    bamm_handle_entry *e = entry_new_in(a, scope);
    e->kind = (uint8_t)kind;
    e->storage = NULL;
    e->base = base;
    e->size = size;
    e->align = align;
    e->region = a;
    scope->live_handles++;
    scope->live_bytes += size;
    g.live_handles++;
    g.live_handle_bytes += size;
    if (size != 0) memset(base, 0, size);
    BAMM_PROFILE_ALLOC(e, size, site);
    return handle_make(e);
}

static void attach_storage(bamm_handle h, bamm_arena *storage) {
    bamm_handle_entry *e = entry_required(h, "attach storage");
    if (storage && !entry_is_local(e))
        rehome_storage(storage, e->scope);
    e->storage = storage;
    if (storage) storage->owner = h;
    if (storage && entry_is_local(e) && e->cleanup) {
        storage->scope_link = e->cleanup;
        storage->scope_next = *e->cleanup;
        if (*e->cleanup) (*e->cleanup)->scope_link = &storage->scope_next;
        *e->cleanup = storage;
    }
}

static bamm_handle alloc_owner_in(bamm_arena *dest, size_t size, size_t align,
                                  int kind BAMM_SITE_PARAM) {
    bamm_handle h =
        alloc_entry_in(dest, size, align, kind BAMM_SITE_ARG(site));
    bamm_handle_entry *e = h.entry;
    bamm_arena *st = arena_new(BAMM_ARENA_STORAGE, "storage", e->scope);
    attach_storage(h, st);
    return h;
}

static void arena_rewind(bamm_arena *a, size_t ckpt_used) {
    BAMM_ASSERT(a->used >= ckpt_used, "arena rewind past checkpoint");
    a->used = ckpt_used;
}

// --- public lifecycle, accounting ------------------------------------------

void bamm_init(int argc, char **argv) {
    if (g.initialized) bamm_panic("bamm_init: already initialized");
    memset(&g, 0, sizeof g);
    bamm_argc = argc;
    bamm_argv = argv;
    const char *poison = getenv("MONK_POISON");
    g.poison = poison && poison[0] != '\0' && strcmp(poison, "0") != 0;
    long ps = sysconf(_SC_PAGESIZE);
    if (ps <= 0) bamm_panic("sysconf page size failed");
    g.page_size = (size_t)ps;
    if ((g.page_size & (g.page_size - 1)) != 0)
        bamm_panic("page size is not a power of two");
    BAMM_PROFILE_START();

    g.arena_cap = 32;
    g.arena_slots = sys_alloc(g.arena_cap * sizeof(bamm_arena_slot));
    g.arena_high = 1;
    g.arena_free_head = 0;

    g.main_arena = arena_new(BAMM_ARENA_MAIN, "main", NULL);
    g.main_id = g.main_arena->id;
    g.initialized = 1;
}

static size_t count_orphan_storages(void) {
    size_t n = 0;
    for (uint32_t i = 1; i < g.arena_high; i++) {
        if (!g.arena_slots[i].alive) continue;
        bamm_arena *a = g.arena_slots[i].arena;
        if (a && a->kind == BAMM_ARENA_STORAGE && handle_none(a->owner))
            n++;
    }
    return n;
}

void bamm_stats_get(bamm_stats *out) {
    require_init();
    if (!out) return;
    reclaim_all();
#ifdef BAMM_PROFILE
    BAMM_ASSERT(p.live_handles == g.live_handles && p.live_bytes == g.live_handle_bytes,
                "profile totals disagree with runtime accounting");
#endif
    memset(out, 0, sizeof *out);
    out->live_arenas = g.live_arenas;
    out->live_handles = g.live_handles;
    out->live_bytes = g.live_handle_bytes;
    out->arena_bytes = g.live_arena_bytes;
    out->committed_bytes = g.live_committed_bytes;
    out->internal_bytes = g.live_meta_bytes;
    out->open_contexts = g.context_len;
    out->storage_arenas = g.live_storage_arenas;
    out->orphan_storages = count_orphan_storages();
}

int bamm_leak_check(bamm_stats *out) {
    require_init();
    if (out) bamm_stats_get(out);
    else reclaim_all();
    int leak = 0;
    if (g.context_len != 0) leak = 1;
    for (uint32_t i = 1; i < g.arena_high; i++) {
        if (!g.arena_slots[i].alive) continue;
        bamm_arena *a = g.arena_slots[i].arena;
        if (!a) continue;
        if (a->kind == BAMM_ARENA_NAMED) leak = 1;
        if (a->kind == BAMM_ARENA_STORAGE && handle_none(a->owner))
            leak = 1;
    }
    return leak ? 0 : 1;
}

int bamm_get_argc(void) {
    return bamm_argc;
}

const char *bamm_get_argv(int index) {
    if (index < 0 || index >= bamm_argc) return NULL;
    return bamm_argv[index];
}

int bamm_shutdown(void) {
    require_init();
    int clean = bamm_leak_check(NULL);
    BAMM_PROFILE_REPORT();
    for (uint32_t i = 1; i < g.arena_high; i++) {
        if (!g.arena_slots[i].alive) continue;
        bamm_arena *a = g.arena_slots[i].arena;
        if (a) arena_destroy(a);
    }
    reclaim_all();
    if (g.contexts)
        sys_free(g.contexts, checked_mul(g.context_cap, sizeof(bamm_context)));
    BAMM_ASSERT(g.live_handles == 0, "handles left after shutdown");
    BAMM_ASSERT(g.live_handle_bytes == 0, "handle bytes left after shutdown");
    BAMM_ASSERT(g.live_arenas == 0, "arenas left after shutdown");
    BAMM_ASSERT(g.live_storage_arenas == 0,
                "storage arenas left after shutdown");
    BAMM_ASSERT(g.live_arena_bytes == 0,
                "arena reservations left after shutdown");
    BAMM_ASSERT(g.live_committed_bytes == 0,
                "committed pages left after shutdown");
    BAMM_PROFILE_RELEASE();
    entry_chunks_free_all();
    scope_chunks_free_all();
    if (g.arena_slots)
        sys_free(g.arena_slots,
                 checked_mul(g.arena_cap, sizeof(bamm_arena_slot)));
    if (g.live_meta_bytes != 0)
        bamm_panic("runtime leak: %zu metadata bytes", g.live_meta_bytes);
    g.initialized = 0;
    memset(&g, 0, sizeof g);
    return clean;
}

void bamm_poison(void *ptr, size_t size) {
    if (!g.poison || !ptr || size == 0) return;
    memset(ptr, 0xA5, size);
}

// --- public arenas, subarenas, using ---------------------------------------

bamm_arena_id bamm_main_arena(void) {
    require_init();
    return g.main_id;
}

bamm_arena_id bamm_current_arena(void) {
    require_init();
    return current_target()->id;
}

bamm_arena_id bamm_arena_open(const char *name) {
    require_init();
    bamm_arena *a = arena_new(BAMM_ARENA_NAMED, name, NULL);
    context_push(BAMM_CTX_ARENA, a, a->id, BAMM_HANDLE_NONE);
    return a->id;
}

void bamm_arena_close(bamm_arena_id id) {
    require_init();
    bamm_arena *a = arena_required(id, "arena_close");
    bamm_context *top = context_top();
    if (!top || top->kind != BAMM_CTX_ARENA || top->arena != a)
        bamm_panic("arena_close: not the active arena");
    context_pop();
    arena_destroy(a);
}

bamm_arena_id bamm_subarena_open(const char *name) {
    return bamm_subarena_open_in(bamm_current_arena(), name);
}

bamm_arena_id bamm_subarena_open_in(bamm_arena_id dest, const char *name) {
    require_init();
    (void)name;
    bamm_arena *a = arena_required(dest, "subarena_open");
    context_push(BAMM_CTX_SUBARENA, a, a->id, BAMM_HANDLE_NONE);
    bamm_context *c = &g.contexts[g.context_len - 1];
    c->ckpt_used = a->used;
    c->ckpt_entries = a->entry_count;
    c->ckpt_serial = last_serial;
    bamm_scope *scope = scope_create(a, a->scope);
    c->scope = scope;
    a->scope = scope;
    return a->id;
}

void bamm_subarena_close(bamm_arena_id id) {
    require_init();
    bamm_context *top = context_top();
    if (!top || top->kind != BAMM_CTX_SUBARENA || top->arena->id != id)
        bamm_panic("subarena_close: not the active subarena");
    bamm_arena *a = top->arena;
    bamm_scope *scope = top->scope;
    bamm_scope *parent = scope->parent;
    size_t old_used = a->used;
    size_t ckpt_used = top->ckpt_used;
    scope_close_token(scope);
    arena_entries_discard(a, top->ckpt_entries);
    arena_rewind(a, ckpt_used);
    if (g.poison && old_used > ckpt_used)
        memset(a->base + ckpt_used, 0xA5, old_used - ckpt_used);
    a->scope = parent;
    context_pop();
    scope_release(scope);
}

void bamm_owner_ensure_storage(bamm_handle owner) {
    require_init();
    bamm_handle_entry *e = entry_required(owner, "owner_ensure_storage");
    if (e->storage) return;
    if (e->kind != BAMM_KIND_OWNER && !entry_is_local(e))
        bamm_panic("owner_ensure_storage: value is not owning");
    bamm_scope *owner_scope = entry_is_local(e) ? NULL : e->scope;
    bamm_arena *storage =
        arena_new(BAMM_ARENA_STORAGE, "storage", owner_scope);
    attach_storage(owner, storage);
}

void bamm_using_open(bamm_handle owner) {
    require_init();
    bamm_handle_entry *e = entry_required(owner, "using_open");
    if (!e->storage) bamm_panic("using_open: value is not owning");
    bamm_arena *storage = e->storage;
    context_push(BAMM_CTX_USING, storage, 0, owner);
}

void bamm_using_close(void) {
    require_init();
    bamm_context *top = context_top();
    if (!top || top->kind != BAMM_CTX_USING)
        bamm_panic("using_close: no active using block");
    context_pop();
}

bamm_arena_id bamm_owner_storage(bamm_handle owner) {
    require_init();
    bamm_handle_entry *e = entry_required(owner, "owner_storage");
    return e->storage ? e->storage->id : BAMM_ARENA_NONE;
}

// --- public allocation and handle access ----------------------------------

// The compiler reserves the entry and payload together, aligned to 8.
// Keep all knowledge of the private entry layout on the C side.
_Static_assert(sizeof(bamm_handle_entry) == 88, "update QBE local entry size");

bamm_handle bamm_local_init(void *slot, size_t size, size_t align,
                            bamm_arena_id dest, void *scope, int owning) {
    require_init();
    if (dest) {
        bamm_arena *a = arena_required(dest, "local_init");
        return owning
                   ? alloc_owner_in(a, size, align, BAMM_KIND_OWNER
                                    BAMM_SITE_ARG(BAMM_SITE()))
                   : alloc_entry_in(a, size, align, BAMM_KIND_RAW
                                    BAMM_SITE_ARG(BAMM_SITE()));
    }
    if (!slot || check_align(align) > 8) bamm_panic("invalid local storage");
    bamm_handle_entry *e = slot;
    *e = (bamm_handle_entry){
        .base = (uint8_t *)(e + 1), .size = size, .align = align,
        .serial = next_serial(), .alive = 1, .cleanup = scope,
        .kind = scope ? BAMM_KIND_STACK : BAMM_KIND_STATIC,
    };
    return handle_make(e);
}

// Only owning values that actually opened storage need cleanup.
void bamm_scope_end(void *scope) {
    bamm_arena **head = scope;
    while (*head) {
        bamm_arena *storage = *head;
        bamm_handle_entry *owner = entry_of(storage->owner);
        if (owner && owner->storage == storage) invalidate_entry(owner);
        else arena_destroy(storage);
    }
}

bamm_handle bamm_alloc(size_t size, size_t align) {
    require_init();
    return alloc_entry_in(current_target(), size, align, BAMM_KIND_RAW
                          BAMM_SITE_ARG(BAMM_SITE()));
}

bamm_handle bamm_alloc_owner(size_t size, size_t align) {
    require_init();
    return alloc_owner_in(current_target(), size, align, BAMM_KIND_OWNER
                          BAMM_SITE_ARG(BAMM_SITE()));
}

bamm_handle bamm_alloc_in(bamm_arena_id dest, size_t size, size_t align) {
    require_init();
    bamm_arena *a = arena_required(dest, "alloc_in");
    return alloc_entry_in(a, size, align, BAMM_KIND_RAW
                          BAMM_SITE_ARG(BAMM_SITE()));
}

bamm_handle bamm_alloc_array_in(bamm_arena_id dest, size_t count,
                                size_t elem_size, size_t align) {
    require_init();
    bamm_arena *a = arena_required(dest, "alloc_in");
    return alloc_entry_in(a, checked_mul(count, elem_size), align,
                          BAMM_KIND_RAW BAMM_SITE_ARG(BAMM_SITE()));
}

bamm_handle bamm_alloc_owner_in(bamm_arena_id dest, size_t size, size_t align) {
    require_init();
    bamm_arena *a = arena_required(dest, "alloc_owner_in");
    return alloc_owner_in(a, size, align, BAMM_KIND_OWNER
                          BAMM_SITE_ARG(BAMM_SITE()));
}

int bamm_handle_is_alive(bamm_handle h) {
    if (!g.initialized) return 0;
    return entry_of(h) ? 1 : 0;
}

size_t bamm_handle_size(bamm_handle h) {
    require_init();
    return entry_required(h, "handle_size")->size;
}

bamm_arena_id bamm_handle_region(bamm_handle h) {
    require_init();
    bamm_handle_entry *e = entry_required(h, "handle_region");
    if (e->storage) return e->storage->id;
    if (e->region) return e->region->id;
    return BAMM_ARENA_NONE;
}

void *bamm_handle_at(bamm_handle h, size_t offset, size_t len) {
    require_init();
    bamm_handle_entry *e = entry_required(h, "handle_at");
    if (offset > e->size || len > e->size - offset)
        bamm_panic("handle_at: bounds check failed");
    return e->base + offset;
}

void bamm_handle_read(bamm_handle h, size_t offset, void *out, size_t len) {
    if (len != 0 && !out) bamm_panic("handle_read: null destination");
    void *p = bamm_handle_at(h, offset, len);
    if (len != 0) memcpy(out, p, len);
}

void bamm_handle_write(bamm_handle h, size_t offset, const void *in, size_t len) {
    if (len != 0 && !in) bamm_panic("handle_write: null source");
    void *p = bamm_handle_at(h, offset, len);
    if (len != 0) memcpy(p, in, len);
}

// --- movement forms ---------------------------------------------------------

// A move transfers bytes to a fresh destination and kills the source handle.
// memmove makes the transfer itself overlap-safe; caller invalidates source.
static void move_bytes(void *dst, const void *src, size_t len) {
    if (len != 0) memmove(dst, src, len);
}

static bamm_arena *movement_dest(bamm_handle src, bamm_arena_id dest,
                                 const char *what) {
    bamm_handle_entry *e = entry_required(src, what);
    bamm_arena *a = arena_required(dest, what);
    if (e->storage && a == e->storage)
        bamm_panic("%s: destination cannot be the value's own storage", what);
    return a;
}

bamm_handle bamm_copy(bamm_handle src, bamm_arena_id dest) {
    require_init();
    bamm_handle_entry *se = entry_required(src, "copy");
    if (se->storage != NULL ||
        (se->kind != BAMM_KIND_RAW && !entry_is_local(se)))
        bamm_panic("copy: owning value; use clone");
    bamm_arena *a = arena_required(dest, "copy");
    size_t size = se->size;
    size_t align = se->align;
    bamm_handle out = alloc_entry_in(a, size, align, BAMM_KIND_RAW
                                     BAMM_SITE_ARG(BAMM_SITE()));
    bamm_handle_entry *oe = entry_required(out, "copy");
    if (size != 0) {
        bamm_handle_entry *cur = entry_required(src, "copy");
        memcpy(oe->base, cur->base, size);
    }
    return out;
}

bamm_handle bamm_transmute(bamm_handle src, bamm_arena_id dest) {
    require_init();
    bamm_arena *a = movement_dest(src, dest, "transmute");
    bamm_handle_entry *se = entry_required(src, "transmute");
    size_t size = se->size;
    size_t align = se->align;
    int kind = entry_is_local(se) ? BAMM_KIND_RAW : se->kind;
    bamm_arena *storage = se->storage;
    bamm_handle out = alloc_entry_in(a, size, align, kind
                                     BAMM_SITE_ARG(BAMM_SITE()));
    bamm_handle_entry *oe = entry_required(out, "transmute");
    if (size != 0) {
        bamm_handle_entry *cur = entry_required(src, "transmute");
        move_bytes(oe->base, cur->base, size);
    }
    oe->storage = storage;
    if (storage) {
        unlink_storage(storage);
        rehome_storage(storage, oe->scope);
        storage->owner = out;
    }
    se = entry_required(src, "transmute");
    se->storage = NULL;
    invalidate_entry(se);
    return out;
}

bamm_handle bamm_clone(bamm_handle src, bamm_arena_id dest) {
    require_init();
    bamm_arena *a = movement_dest(src, dest, "clone");
    bamm_handle_entry *se = entry_required(src, "clone");
    if (se->kind == BAMM_KIND_RAW || entry_is_local(se)) {
        size_t size = se->size;
        size_t align = se->align;
        bamm_handle out = alloc_entry_in(a, size, align, BAMM_KIND_RAW
                                         BAMM_SITE_ARG(BAMM_SITE()));
        bamm_handle_entry *oe = entry_required(out, "clone");
        if (size != 0) {
            bamm_handle_entry *cur = entry_required(src, "clone");
            memcpy(oe->base, cur->base, size);
        }
        return out;
    }
    bamm_panic("clone: user owning type must be lowered by the compiler");
}

bamm_handle bamm_transmute_deep(bamm_handle src, bamm_arena_id dest) {
    require_init();
    (void)movement_dest(src, dest, "transmute/deep");
    bamm_handle_entry *se = entry_required(src, "transmute/deep");
    if (se->kind == BAMM_KIND_RAW || entry_is_local(se))
        return bamm_transmute(src, dest);
    bamm_panic("transmute/deep: user owning type must be lowered by the compiler");
}

typedef struct bamm_clone_entry {
    bamm_handle old_handle;
    bamm_handle new_handle;
} bamm_clone_entry;

// Source and destination descriptors live in generated clone frames.
// Only a back edge to an active view should share the cloned backing.
typedef struct clone_view {
    const bamm_slice *source, *result;
    struct clone_view *parent;
} clone_view;

_Static_assert(sizeof(clone_view) == 24, "update QBE clone view frame size");

typedef struct bamm_clone_map {
    clone_view *views;
    bamm_clone_entry *entries;
    size_t cap;
    size_t len;
} bamm_clone_map;

static size_t clone_map_hash(bamm_handle h) {
    uint64_t x = (uint64_t)(uintptr_t)h.entry;
    x ^= h.serial + UINT64_C(0x9e3779b97f4a7c15) + (x << 6) + (x >> 2);
    x ^= x >> 33;
    x *= UINT64_C(0xff51afd7ed558ccd);
    x ^= x >> 33;
    return (size_t)x;
}

static int handle_same(bamm_handle a, bamm_handle b) {
    return a.entry == b.entry && a.serial == b.serial;
}

int bamm_clone_view_enter(void *ptr, void *slot, const bamm_slice *src, bamm_slice *out) {
    bamm_clone_map *map = ptr;
    for (clone_view *v = map->views; v; v = v->parent) {
        if (handle_same(src->storage, v->source->storage) &&
            src->offset == v->source->offset && src->len == v->source->len) {
            *out = *v->result;
            return 0;
        }
    }
    clone_view *view = slot;
    *view = (clone_view){src, out, map->views};
    map->views = view;
    return 1;
}

void bamm_clone_view_leave(void *ptr) {
    bamm_clone_map *map = ptr;
    map->views = map->views->parent;
}

static size_t clone_map_slot(const bamm_clone_entry *entries, size_t cap,
                             bamm_handle old_handle) {
    size_t mask = cap - 1;
    size_t i = clone_map_hash(old_handle) & mask;
    while (!handle_none(entries[i].old_handle) &&
           !handle_same(entries[i].old_handle, old_handle))
        i = (i + 1) & mask;
    return i;
}

static void clone_map_grow(bamm_clone_map *m) {
    size_t new_cap = m->cap ? checked_mul(m->cap, 2) : 8;
    bamm_clone_entry *entries =
        sys_alloc(checked_mul(new_cap, sizeof *entries));
    memset(entries, 0, checked_mul(new_cap, sizeof *entries));
    if (m->entries) {
        for (size_t i = 0; i < m->cap; i++) {
            bamm_handle old_handle = m->entries[i].old_handle;
            if (handle_none(old_handle)) continue;
            size_t slot = clone_map_slot(entries, new_cap, old_handle);
            entries[slot] = m->entries[i];
        }
        sys_free(m->entries, checked_mul(m->cap, sizeof *m->entries));
    }
    m->entries = entries;
    m->cap = new_cap;
}

void *bamm_clone_map_new(void) {
    require_init();
    bamm_clone_map *m = sys_alloc(sizeof *m);
    memset(m, 0, sizeof *m);
    return m;
}

bamm_handle bamm_clone_map_get(const void *ptr, bamm_handle old_handle) {
    require_init();
    const bamm_clone_map *m = ptr;
    if (!m || handle_none(old_handle) || m->cap == 0) return BAMM_HANDLE_NONE;
    size_t slot = clone_map_slot(m->entries, m->cap, old_handle);
    if (handle_none(m->entries[slot].old_handle)) return BAMM_HANDLE_NONE;
    return m->entries[slot].new_handle;
}

void bamm_clone_map_put(void *ptr, bamm_handle old_handle,
                        bamm_handle new_handle) {
    require_init();
    bamm_clone_map *m = ptr;
    if (!m) bamm_panic("clone_map_put: null map");
    if (handle_none(old_handle)) return;
    if (m->cap == 0 || checked_mul(checked_add(m->len, 1), 4) > checked_mul(m->cap, 3))
        clone_map_grow(m);
    size_t slot = clone_map_slot(m->entries, m->cap, old_handle);
    if (handle_none(m->entries[slot].old_handle)) {
        m->entries[slot].old_handle = old_handle;
        m->len++;
    }
    m->entries[slot].new_handle = new_handle;
}

void bamm_clone_map_free(void *ptr) {
    bamm_clone_map *m = ptr;
    if (!m) return;
    if (m->entries)
        sys_free(m->entries, checked_mul(m->cap, sizeof *m->entries));
    sys_free(m, sizeof *m);
}

void bamm_clone_map_invalidate_sources(void *ptr) {
    bamm_clone_map *m = ptr;
    if (!m) return;
    if (m->entries) {
        for (size_t i = 0; i < m->cap; i++) {
            bamm_handle old_handle = m->entries[i].old_handle;
            if (handle_none(old_handle)) continue;
            bamm_handle_entry *e = entry_of(old_handle);
            if (e) invalidate_entry(e);
        }
        sys_free(m->entries, checked_mul(m->cap, sizeof *m->entries));
    }
    sys_free(m, sizeof *m);
}

void bamm_invalidate(bamm_handle h) {
    require_init();
    bamm_handle_entry *e = entry_required(h, "invalidate");
    invalidate_entry(e);
}

typedef struct {
    bamm_handle_entry *entry;
    bamm_trace_fn trace;
} trace_job;

typedef struct {
    trace_job *jobs;
    size_t count, capacity;
    trace_job local[16];
} trace_queue;

static void trace_push(trace_queue *q, bamm_handle_entry *e, bamm_trace_fn trace) {
    if (!q->jobs) {
        q->jobs = q->local;
        q->capacity = sizeof q->local / sizeof q->local[0];
    }
    if (q->count == q->capacity) {
        size_t bytes = checked_mul(q->capacity, sizeof(trace_job));
        trace_job *jobs = sys_alloc(checked_mul(bytes, 2));
        memcpy(jobs, q->jobs, bytes);
        if (q->jobs != q->local) sys_free(q->jobs, bytes);
        q->jobs = jobs;
        q->capacity *= 2;
    }
    q->jobs[q->count++] = (trace_job){e, trace};
}

static void trace_free(trace_queue *q) {
    if (q->jobs && q->jobs != q->local)
        sys_free(q->jobs, q->capacity * sizeof(trace_job));
}

typedef struct {
    bamm_context *checkpoint; // Non-null for escape.
    trace_queue work;
    // Deep transmutation discovers the entire graph before moving bytes.
    bamm_handle_entry *source;
    bamm_clone_map *map;
    trace_queue pending;
    int rewrite;
} trace_state;

static int same_move_region(const bamm_handle_entry *root, const bamm_handle_entry *e) {
    if (entry_is_local(root))
        return root->kind == e->kind && root->cleanup == e->cleanup;
    return root->scope == e->scope;
}

static void visit_move_child(trace_state *state, const void *slot,
                             bamm_handle h, bamm_trace_fn trace) {
    bamm_handle mapped = bamm_clone_map_get(state->map, h);
    if (state->rewrite) {
        // Only destination objects and retained owned storage are visited
        // during this pass. A slice's offset and length stay untouched.
        if (!handle_none(mapped)) memcpy((void *)slot, &mapped, sizeof mapped);
        return;
    }
    if (!handle_none(mapped)) return;
    bamm_handle_entry *e = entry_required(h, "transmute/deep");
    if (!same_move_region(state->source, e)) {
        if (!e->region || e->region->kind != BAMM_ARENA_STORAGE) return;
        // A field may refer to a backing before we see its owner.
        if (handle_none(bamm_clone_map_get(state->map, e->region->owner))) {
            trace_push(&state->pending, e, trace);
            return;
        }
    }
    bamm_clone_map_put(state->map, h, h);
    trace_push(&state->work, e, trace);
}

void bamm_trace_child(void *ctx, const void *slot, bamm_trace_fn trace) {
    trace_state *state = ctx;
    bamm_context *top = state->checkpoint;
    bamm_handle h;
    memcpy(&h, slot, sizeof h);
    if (handle_none(h)) return;
    if (!top) {
        visit_move_child(state, slot, h, trace);
        return;
    }
    if (h.serial <= top->ckpt_serial) return;
    bamm_handle_entry *e = entry_required(h, "escape/deep");
    if (e->trace_gen == top->scope->active_gen) return;

    // Storage arenas have their owner's birth scope as parent. They can
    // contain edges back into this checkpoint, but their bytes stay put.
    bamm_scope *scope = e->scope;
    while (scope && scope != top->scope) scope = scope->parent;
    if (!scope) return;
    e->trace_gen = top->scope->active_gen;
    if (trace) trace_push(&state->work, e, trace);
}

static void trace_reachable(bamm_context *top, bamm_handle root, bamm_trace_fn trace) {
    trace_state state = {.checkpoint = top};
    bamm_trace_child(&state, &root, trace);
    while (state.work.count) {
        trace_job job = state.work.jobs[--state.work.count];
        job.trace(&state, job.entry->base, job.entry->size);
    }
    trace_free(&state.work);
}

bamm_handle bamm_transmute_graph(bamm_handle root, bamm_arena_id dest, bamm_trace_fn trace) {
    require_init();
    if (handle_none(root)) return root;
    (void)movement_dest(root, dest, "transmute/deep");
    trace_state state = {.source = root.entry, .map = bamm_clone_map_new()};
    bamm_trace_child(&state, &root, trace);
    size_t next = 0;
    do {
        while (next < state.work.count) {
            trace_job job = state.work.jobs[next++];
            if (job.trace) job.trace(&state, job.entry->base, job.entry->size);
        }
        size_t pending = state.pending.count;
        state.pending.count = 0;
        for (size_t i = 0; i < pending; i++) {
            trace_job job = state.pending.jobs[i];
            bamm_handle h = handle_make(job.entry);
            bamm_trace_child(&state, &h, job.trace);
        }
    } while (next < state.work.count);
    trace_free(&state.pending);

    // Allocate before rewriting. Destination growth can relocate a whole
    // arena, so retain entries across moves, never pointers into their bytes.
    for (size_t i = 0; i < state.work.count; ++i) {
        trace_job *job = &state.work.jobs[i];
        if (!same_move_region(state.source, job->entry)) continue;
        bamm_handle old = handle_make(job->entry);
        bamm_handle moved = bamm_transmute(old, dest);
        bamm_clone_map_put(state.map, old, moved);
        job->entry = moved.entry;
    }
    state.rewrite = 1;
    for (size_t i = 0; i < state.work.count; ++i) {
        trace_job job = state.work.jobs[i];
        if (job.trace) job.trace(&state, job.entry->base, job.entry->size);
    }
    bamm_handle out = bamm_clone_map_get(state.map, root);
    trace_free(&state.work);
    bamm_clone_map_free(state.map);
    return out;
}

// The storage tree stays in place. Only checkpoint-local garbage loses
// its entries and any storage it owns. The owner relation is acyclic.
static void sweep_storage(bamm_arena *storage, const bamm_context *top) {
    for (size_t i = 0; i < storage->entry_count; ++i) {
        bamm_handle_entry *e = arena_entry_at(storage, i);
        if (e->serial <= top->ckpt_serial || !entry_of(handle_make(e))) continue;
        if (e->trace_gen != top->scope->active_gen)
            invalidate_entry(e);
        else if (e->storage)
            sweep_storage(e->storage, top);
    }
}

static void promote_entry(bamm_handle_entry *e, bamm_scope *scope) {
    bamm_scope *parent = scope->parent;
    uint8_t *dest = arena_bump(e->region, e->size, e->align);
    BAMM_ASSERT(dest <= e->base, "escape moved an entry forward");
    if (e->size) memmove(dest, e->base, e->size);
    e->base = dest;
    BAMM_PROFILE_PROMOTE(e, parent);
    e->scope = parent;
    e->scope_gen = parent->active_gen;
    scope->live_handles--;
    scope->live_bytes -= e->size;
    parent->live_handles++;
    parent->live_bytes += e->size;
    rehome_storage(e->storage, parent);
}

static bamm_handle escape_value(bamm_handle value, bamm_trace_fn trace) {
    require_init();
    bamm_context *top = context_top();
    if (!top || top->kind != BAMM_CTX_SUBARENA)
        bamm_panic("escape: not inside a subarena");
    bamm_arena *a = top->arena;
    bamm_scope *scope = top->scope;
    bamm_handle_entry *root = handle_none(value) ? NULL : entry_required(value, "escape");
    if (!root || root->serial <= top->ckpt_serial) {
        bamm_subarena_close(a->id);
        return value;
    }
    if (entry_is_local(root)) bamm_panic("escape: cannot escape stack storage");
    if (root->scope != scope) {
        for (bamm_scope *s = root->scope; s; s = s->parent)
            if (s == scope) bamm_panic("escape: root belongs to a temporary owner");
        bamm_subarena_close(a->id);
        return value;
    }
    if (trace) trace_reachable(top, value, trace);
    size_t old_used = a->used;
    arena_rewind(a, top->ckpt_used);
    size_t keep = root->index + 1;
    if (!trace) {
        promote_entry(root, scope);
    } else {
        // Allocation order matters: a later move could overwrite an earlier
        // object's source. Holes below a survivor must never be reused.
        for (size_t i = top->ckpt_entries; i < a->entry_count; ++i) {
            bamm_handle_entry *e = arena_entry_at(a, i);
            if (e->trace_gen == scope->active_gen) {
                if (e->storage) sweep_storage(e->storage, top);
                promote_entry(e, scope);
                keep = i + 1;
            }
        }
    }
    // Closing the token invalidates all unmarked entries, including holes.
    scope_close_token(scope);
    arena_entries_discard(a, keep);
    if (g.poison && old_used > a->used)
        memset(a->base + a->used, 0xA5, old_used - a->used);
    a->scope = scope->parent;
    context_pop();
    scope_release(scope);
    return value;
}

bamm_handle bamm_escape(bamm_handle value) {
    return escape_value(value, NULL);
}

bamm_handle bamm_escape_deep(bamm_handle value, bamm_trace_fn trace) {
    if (!trace) bamm_panic("escape/deep: missing trace function");
    return escape_value(value, trace);
}

// --- slices -----------------------------------------------------------------

static void slice_validate(const bamm_slice *s, size_t elem_size,
                           const char *what) {
    if (!s || elem_size == 0) bamm_panic("%s: invalid slice", what);
    bamm_handle_entry *e = entry_of(s->storage);
    if (!e) bamm_panic("%s: slice storage is dead", what);
    size_t total = checked_add(s->offset, s->len);
    size_t bytes = checked_mul(total, elem_size);
    if (bytes > e->size) bamm_panic("%s: slice out of bounds", what);
}

void bamm_slice_all(bamm_handle storage, size_t elem_size, bamm_slice *out) {
    require_init();
    if (!out || elem_size == 0) bamm_panic("slice_all: invalid argument");
    bamm_handle_entry *e = entry_required(storage, "slice_all");
    if (e->size % elem_size != 0)
        bamm_panic("slice_all: allocation size is not a multiple of elem_size");
    out->storage = storage;
    out->offset = 0;
    out->len = e->size / elem_size;
}

void *bamm_slice_cstr(const bamm_slice *s, bamm_arena_id dest) {
    require_init();
    if (!s) bamm_panic("slice_cstr: null slice");
    slice_validate(s, 1, "slice_cstr");
    size_t len = s->len;
    size_t bytes = checked_add(len, 1);
    bamm_arena *a = arena_required(dest, "slice_cstr");
    bamm_handle h = alloc_entry_in(a, bytes, 1, BAMM_KIND_RAW
                                   BAMM_SITE_ARG(BAMM_SITE()));
    char *out = bamm_handle_at(h, 0, bytes);
    const char *src = bamm_handle_at(s->storage, s->offset, len);
    if (len) memcpy(out, src, len);
    out[len] = '\0';
    return out;
}

void bamm_slice_sub(const bamm_slice *s, size_t start, size_t end,
                    bamm_slice *out) {
    require_init();
    if (!s || !out) bamm_panic("slice_sub: invalid argument");
    entry_required(s->storage, "slice_sub");
    if (start > end || end > s->len) bamm_panic("slice_sub: bounds");
    bamm_slice tmp;
    tmp.storage = s->storage;
    tmp.offset = checked_add(s->offset, start);
    tmp.len = end - start;
    *out = tmp;
}

size_t bamm_slice_len(const bamm_slice *s) {
    require_init();
    if (!s) bamm_panic("slice_len: null slice");
    entry_required(s->storage, "slice_len");
    return s->len;
}

void *bamm_slice_at(const bamm_slice *s, size_t elem_size, size_t index) {
    require_init();
    slice_validate(s, elem_size, "slice_at");
    if (index >= s->len) bamm_panic("slice_at: index out of bounds");
    bamm_handle_entry *e = entry_of(s->storage);
    size_t idx = checked_add(s->offset, index);
    size_t off = checked_mul(idx, elem_size);
    if (off > e->size || elem_size > e->size - off)
        bamm_panic("slice_at: backing bounds");
    return e->base + off;
}

void bamm_slice_copy(const bamm_slice *dst, const bamm_slice *src,
                     size_t elem_size) {
    require_init();
    slice_validate(dst, elem_size, "slice_copy");
    slice_validate(src, elem_size, "slice_copy");
    if (dst->len != src->len) bamm_panic("slice_copy: length mismatch");
    if (dst->len == 0) return;
    void *dp = bamm_slice_at(dst, elem_size, 0);
    const void *sp = bamm_slice_at(src, elem_size, 0);
    memmove(dp, sp, checked_mul(dst->len, elem_size));
}

void bamm_slice_append(const bamm_slice *s, const void *value,
                       size_t elem_size, size_t elem_align,
                       bamm_slice *out) {
    require_init();
    if (!s || !value || !out || elem_size == 0)
        bamm_panic("slice_append: invalid argument");
    slice_validate(s, elem_size, "slice_append");
    if (s->len == SIZE_MAX) bamm_panic("slice_append: length overflow");
    size_t new_len = s->len + 1;
    bamm_handle_entry *se = entry_required(s->storage, "slice_append");
    if (entry_is_local(se) || se->region == NULL)
        bamm_panic("slice_append: cannot append to a stack/static handle");
    bamm_arena *a = se->region;
    size_t capacity = se->size / elem_size;
    if (s->offset == 0 && new_len <= capacity) {
        memmove(se->base + checked_mul(s->len, elem_size), value, elem_size);
        *out = *s;
        out->len = new_len;
        return;
    }
    size_t cap = new_len;
    if (cap > 4) {
        if (cap > SIZE_MAX / 2) bamm_panic("slice_append: size overflow");
        cap *= 2;
    }
    size_t bytes = checked_mul(cap, elem_size);
    bamm_handle out_handle = alloc_entry_in(a, bytes, elem_align, BAMM_KIND_RAW
                                            BAMM_SITE_ARG(BAMM_SITE()));
    bamm_handle_entry *oe = entry_required(out_handle, "slice_append");
    if (s->len != 0) {
        se = entry_required(s->storage, "slice_append");
        memmove(oe->base, se->base + checked_mul(s->offset, elem_size),
                checked_mul(s->len, elem_size));
    }
    memmove(oe->base + checked_mul(s->len, elem_size), value, elem_size);
    out->storage = out_handle;
    out->offset = 0;
    out->len = new_len;
}

size_t bamm_table_find(const bamm_slice *keys, size_t key_size, int key_kind,
                       const void *key) {
    require_init();
    if (!keys || !key || key_size == 0)
        bamm_panic("table_find: invalid argument");
    slice_validate(keys, key_size, "table_find");
    size_t len = keys->len;
    if (key_kind == 1) {
        if (key_size != sizeof(bamm_slice))
            bamm_panic("table_find: invalid slice key size");
        const bamm_slice *needle = key;
        slice_validate(needle, 1, "table_find");
        const unsigned char *np = NULL;
        if (needle->len != 0) {
            bamm_handle_entry *ne = entry_of(needle->storage);
            np = ne->base + needle->offset;
        }
        for (size_t i = 0; i < len; i++) {
            const bamm_slice *entry = bamm_slice_at(keys, key_size, i);
            if (entry->len != needle->len) continue;
            if (entry->len == 0) return i;
            slice_validate(entry, 1, "table_find");
            bamm_handle_entry *ee = entry_of(entry->storage);
            const unsigned char *ep = ee->base + entry->offset;
            if (memcmp(ep, np, entry->len) == 0) return i;
        }
        return len;
    }
    if (key_kind != 0) bamm_panic("table_find: unknown key kind");
    for (size_t i = 0; i < len; i++) {
        const void *entry = bamm_slice_at(keys, key_size, i);
        if (memcmp(entry, key, key_size) == 0) return i;
    }
    return len;
}


// --- builtin formatting and stdout -----------------------------------------

static int format_piece_text(const bamm_piece *p, char *buf, size_t cap) {
    switch (p->kind) {
    case BAMM_PIECE_STATIC: {
        size_t len = (size_t)p->b;
        if (len != 0 && !p->a) bamm_panic("format: null static piece");
        if (buf) {
            if (len > cap) bamm_panic("format: length mismatch");
            if (len) memcpy(buf, (const void *)(uintptr_t)p->a, len);
        }
        if (len > (size_t)INT32_MAX) bamm_panic("format: piece too long");
        return (int)len;
    }
    case BAMM_PIECE_SLICE: {
        bamm_slice s;
        s.storage = p->storage;
        s.offset = (size_t)p->a;
        s.len = (size_t)p->b;
        slice_validate(&s, 1, "format");
        if (s.len > (size_t)INT32_MAX) bamm_panic("format: piece too long");
        if (buf) {
            const void *src = bamm_handle_at(s.storage, s.offset, s.len);
            if (s.len) memcpy(buf, src, s.len);
        }
        return (int)s.len;
    }
    case BAMM_PIECE_SIGNED: {
        long long v = (long long)(int64_t)p->a;
        char tmp[64];
        int n = snprintf(tmp, sizeof tmp, "%lld", v);
        if (n < 0) bamm_panic("format: signed conversion failed");
        if (buf) {
            if ((size_t)n > cap) bamm_panic("format: length mismatch");
            memcpy(buf, tmp, (size_t)n);
        }
        return n;
    }
    case BAMM_PIECE_UNSIGNED: {
        unsigned long long v = (unsigned long long)p->a;
        char tmp[64];
        int n = snprintf(tmp, sizeof tmp, "%llu", v);
        if (n < 0) bamm_panic("format: unsigned conversion failed");
        if (buf) {
            if ((size_t)n > cap) bamm_panic("format: length mismatch");
            memcpy(buf, tmp, (size_t)n);
        }
        return n;
    }
    case BAMM_PIECE_F32: {
        float f = 0.0f;
        if (!p->a) bamm_panic("format: null f32 slot");
        memcpy(&f, (const void *)(uintptr_t)p->a, sizeof f);
        double d = (double)f;
        char tmp[128];
        int n = snprintf(tmp, sizeof tmp, "%g", d);
        if (n < 0) bamm_panic("format: float conversion failed");
        if (buf) {
            if ((size_t)n > cap) bamm_panic("format: length mismatch");
            memcpy(buf, tmp, (size_t)n);
        }
        return n;
    }
    case BAMM_PIECE_F64: {
        double d = 0.0;
        if (!p->a) bamm_panic("format: null f64 slot");
        memcpy(&d, (const void *)(uintptr_t)p->a, sizeof d);
        char tmp[128];
        int n = snprintf(tmp, sizeof tmp, "%g", d);
        if (n < 0) bamm_panic("format: float conversion failed");
        if (buf) {
            if ((size_t)n > cap) bamm_panic("format: length mismatch");
            memcpy(buf, tmp, (size_t)n);
        }
        return n;
    }
    case BAMM_PIECE_BOOL: {
        const char *text = p->a ? "true" : "false";
        size_t len = strlen(text);
        if (buf) {
            if (len > cap) bamm_panic("format: length mismatch");
            memcpy(buf, text, len);
        }
        return (int)len;
    }
    default:
        bamm_panic("format: unknown piece kind");
    }
}

static size_t format_piece_len(const bamm_piece *p) {
    int n = format_piece_text(p, NULL, 0);
    if (n < 0) bamm_panic("format: length computation failed");
    return (size_t)n;
}

void bamm_format(bamm_arena_id dest, const bamm_piece *pieces, size_t count,
                 bamm_slice *out) {
    require_init();
    if (!out || (count != 0 && !pieces))
        bamm_panic("format: invalid argument");
    bamm_arena *format_arena = arena_required(dest, "format");
    size_t total = 0;
    for (size_t i = 0; i < count; i++)
        total = checked_add(total, format_piece_len(&pieces[i]));
    bamm_handle h = alloc_entry_in(format_arena, total, 1, BAMM_KIND_RAW
                                   BAMM_SITE_ARG(BAMM_SITE()));
    char *dst = total ? (char *)bamm_handle_at(h, 0, total) : NULL;
    size_t pos = 0;
    for (size_t i = 0; i < count; i++) {
        size_t len = format_piece_len(&pieces[i]);
        if (len == 0) continue;
        int n = format_piece_text(&pieces[i], dst + pos, len);
        if (n < 0 || (size_t)n != len)
            bamm_panic("format: formatting failed");
        pos += len;
    }
    BAMM_ASSERT(pos == total, "format length mismatch");
    out->storage = h;
    out->offset = 0;
    out->len = total;
}

void bamm_write_stdout(const bamm_slice *s, int newline) {
    require_init();
    if (!s) bamm_panic("write_stdout: null slice");
    slice_validate(s, 1, "write_stdout");
    const uint8_t *src =
        (const uint8_t *)bamm_handle_at(s->storage, s->offset, s->len);
    size_t written = 0;
    while (written < s->len) {
        ssize_t n = write(STDOUT_FILENO, src + written, s->len - written);
        if (n <= 0) break;
        written += (size_t)n;
    }
    if (newline) {
        const char nl = '\n';
        size_t done = 0;
        while (done < 1) {
            ssize_t n = write(STDOUT_FILENO, &nl + done, 1 - done);
            if (n <= 0) break;
            done += (size_t)n;
        }
    }
}

void bamm_assert_fail(const bamm_slice *msg) {
    require_init();
    if (!msg) bamm_panic("assert_fail: null slice");
    slice_validate(msg, 1, "assert_fail");
    const uint8_t *src =
        (const uint8_t *)bamm_handle_at(msg->storage, msg->offset, msg->len);
    const char prefix[] = "assertion failed: ";
    size_t pos = 0;
    while (pos < sizeof(prefix) - 1) {
        ssize_t n = write(STDERR_FILENO, prefix + pos, sizeof(prefix) - 1 - pos);
        if (n <= 0) break;
        pos += (size_t)n;
    }
    size_t written = 0;
    while (written < msg->len) {
        ssize_t n = write(STDERR_FILENO, src + written, msg->len - written);
        if (n <= 0) break;
        written += (size_t)n;
    }
    const char nl = '\n';
    size_t done = 0;
    while (done < 1) {
        ssize_t n = write(STDERR_FILENO, &nl + done, 1 - done);
        if (n <= 0) break;
        done += (size_t)n;
    }
    _exit(1);
}

// --- non-owning slices ------------------------------------------------------
