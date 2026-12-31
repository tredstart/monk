#define _GNU_SOURCE
#include "bamm.h"

#include <errno.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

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
    BAMM_ARENA_STORAGE = 2,
    BAMM_ARENA_SIDE = 3
};

enum {
    BAMM_CTX_ARENA = 0,
    BAMM_CTX_SUBARENA = 1,
    BAMM_CTX_USING = 2
};

#define BAMM_ARENA_RESERVE (UINT64_C(16) << 20)
#define BAMM_COMMIT_BATCH (UINT64_C(64) << 10)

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
    bamm_handle_entry *entries;
    struct bamm_arena *parent;
    struct bamm_arena *side;
} bamm_arena;

// Layout is shared with QBE-generated stack/static entries (88 bytes, align 8).
struct bamm_handle_entry {
    uint8_t *base;
    size_t size;
    uint64_t serial;
    bamm_arena *region;
    uint8_t alive;
    uint8_t kind;
    uint8_t pad[6];
    uint64_t order;
    bamm_arena *storage;
    size_t align;
    bamm_handle_entry *prev;
    bamm_handle_entry *next;
    union {
        bamm_handle_entry *free_next;
        bamm_arena **scope; // For local entries only.
    };
};

#define BAMM_ENTRY_CHUNK 1024

typedef struct bamm_entry_chunk {
    struct bamm_entry_chunk *next;
    size_t used;
    bamm_handle_entry entries[BAMM_ENTRY_CHUNK];
} bamm_entry_chunk;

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
    uint64_t ckpt_order;
} bamm_context;

typedef struct bamm_state {
    int initialized;
    size_t page_size;

    bamm_entry_chunk *entry_chunks;
    bamm_handle_entry *free_entries;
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
    uint64_t next_order;

    size_t live_arena_bytes;
    size_t live_committed_bytes;
    size_t live_meta_bytes;
} bamm_state;

static bamm_state g;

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
    for (bamm_handle_entry *e = a->entries; e; e = e->next) {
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

// --- handle entries ---------------------------------------------------------

static bamm_handle_entry *entry_new(void) {
    bamm_handle_entry *e;
    uint64_t serial = 1;
    if (g.free_entries) {
        e = g.free_entries;
        g.free_entries = e->free_next;
        serial = e->serial ? e->serial : 1;
    } else {
        bamm_entry_chunk *chunk = g.entry_chunks;
        if (!chunk || chunk->used == BAMM_ENTRY_CHUNK) {
            chunk = sys_alloc(sizeof *chunk);
            memset(chunk, 0, sizeof *chunk);
            chunk->next = g.entry_chunks;
            g.entry_chunks = chunk;
        }
        e = &chunk->entries[chunk->used++];
    }
    memset(e, 0, sizeof *e);
    e->serial = serial;
    e->alive = 1;
    return e;
}

static int entry_is_local(const bamm_handle_entry *e) {
    return e->kind == BAMM_KIND_STACK || e->kind == BAMM_KIND_STATIC;
}

static void entry_link_arena(bamm_handle_entry *e, bamm_arena *a) {
    e->region = a;
    e->prev = NULL;
    e->next = a->entries;
    if (a->entries) a->entries->prev = e;
    a->entries = e;
}

static void entry_unlink(bamm_handle_entry *e) {
    BAMM_ASSERT(e->region != NULL, "unlinking an entry without a region");
    if (e->prev) {
        e->prev->next = e->next;
    } else {
        e->region->entries = e->next;
    }
    if (e->next) e->next->prev = e->prev;
}

static void entry_free(bamm_handle_entry *e) {
    BAMM_ASSERT(e->alive, "releasing non-live handle entry");
    if (entry_is_local(e))
        bamm_panic("entry_free: stack/static handle entry is not runtime-owned");
    entry_unlink(e);
    size_t size = e->size;
    uint64_t serial = e->serial + 1;
    if (serial == 0) serial = 1;
    memset(e, 0, sizeof *e);
    e->serial = serial;
    e->free_next = g.free_entries;
    g.free_entries = e;
    BAMM_ASSERT(g.live_handles > 0 && g.live_handle_bytes >= size,
                "handle accounting underflow");
    g.live_handles--;
    g.live_handle_bytes -= size;
}

static void entry_chunks_free(void) {
    bamm_entry_chunk *chunk = g.entry_chunks;
    while (chunk) {
        bamm_entry_chunk *next = chunk->next;
        sys_free(chunk, sizeof *chunk);
        chunk = next;
    }
    g.entry_chunks = NULL;
    g.free_entries = NULL;
}

static bamm_handle_entry *entry_of(bamm_handle h) {
    bamm_handle_entry *e = h.entry;
    if (!e || !e->alive || e->serial != h.serial) return NULL;
    return e;
}

static bamm_handle_entry *entry_required(bamm_handle h, const char *what) {
    bamm_handle_entry *e = entry_of(h);
    if (!e) bamm_panic("%s: dead or invalid handle", what);
    return e;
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

static bamm_arena *arena_new(int kind, const char *name) {
    bamm_arena *a = sys_alloc(sizeof *a);
    memset(a, 0, sizeof *a);
    size_t reserve = kind == BAMM_ARENA_STORAGE
                         ? g.page_size
                         : align_up_size(BAMM_ARENA_RESERVE, g.page_size);
    a->kind = kind;
    a->owner = BAMM_HANDLE_NONE;
    a->parent = NULL;
    a->side = NULL;
    copy_name(a->name, sizeof a->name, name);
    a->base = arena_map(reserve, g.page_size, 0);
    a->reserve = reserve;
    a->committed = 0;
    a->used = 0;
    a->max_align = 1;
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
    return slot->arena;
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

static void arena_destroy(bamm_arena *a);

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

static void arena_destroy(bamm_arena *a) {
    if (!a) return;
    if (a->destroying) return;
    a->destroying = 1;
    unlink_storage(a);
    if (a->side) {
        bamm_arena *side = a->side;
        a->side = NULL;
        side->parent = NULL;
        arena_destroy(side);
    }
    while (a->entries) invalidate_entry(a->entries);
    BAMM_ASSERT(g.live_arena_bytes >= a->reserve,
                "arena reservation accounting underflow");
    BAMM_ASSERT(g.live_committed_bytes >= a->committed,
                "committed accounting underflow");
    g.live_arena_bytes -= a->reserve;
    g.live_committed_bytes -= a->committed;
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
                                  int kind) {
    if (!a || a->destroying) bamm_panic("allocation in dead arena");
    align = check_align(align);
    uint8_t *base = arena_bump(a, size, align);
    bamm_handle_entry *e = entry_new();
    e->kind = (uint8_t)kind;
    e->order = ++g.next_order;
    e->storage = NULL;
    e->base = base;
    e->size = size;
    e->align = align;
    entry_link_arena(e, a);
    g.live_handles++;
    g.live_handle_bytes += size;
    return handle_make(e);
}

static void attach_storage(bamm_handle h, bamm_arena *storage) {
    bamm_handle_entry *e = entry_required(h, "attach storage");
    e->storage = storage;
    if (storage) storage->owner = h;
    if (storage && entry_is_local(e) && e->scope) {
        storage->scope_link = e->scope;
        storage->scope_next = *e->scope;
        if (*e->scope) (*e->scope)->scope_link = &storage->scope_next;
        *e->scope = storage;
    }
}

static bamm_handle alloc_owner_in(bamm_arena *dest, size_t size, size_t align,
                                  int kind) {
    bamm_handle h = alloc_entry_in(dest, size, align, kind);
    bamm_arena *st = arena_new(BAMM_ARENA_STORAGE, "storage");
    attach_storage(h, st);
    return h;
}

static void invalidate_handles_after(bamm_arena *a, uint64_t order,
                                     bamm_handle_entry *skip) {
    bamm_handle_entry *e = a->entries;
    while (e) {
        bamm_handle_entry *next = e->next;
        if (e != skip && e->order > order) invalidate_entry(e);
        e = next;
    }
}

static void arena_rewind(bamm_arena *a, size_t ckpt_used) {
    BAMM_ASSERT(a->used >= ckpt_used, "arena rewind past checkpoint");
    if (a->used > ckpt_used)
        memset(a->base + ckpt_used, 0, a->used - ckpt_used);
    a->used = ckpt_used;
}

// --- public lifecycle, accounting ------------------------------------------

void bamm_init(int argc, char **argv) {
    if (g.initialized) bamm_panic("bamm_init: already initialized");
    memset(&g, 0, sizeof g);
    bamm_argc = argc;
    bamm_argv = argv;
    long ps = sysconf(_SC_PAGESIZE);
    if (ps <= 0) bamm_panic("sysconf page size failed");
    g.page_size = (size_t)ps;
    if ((g.page_size & (g.page_size - 1)) != 0)
        bamm_panic("page size is not a power of two");

    g.arena_cap = 32;
    g.arena_slots = sys_alloc(g.arena_cap * sizeof(bamm_arena_slot));
    g.arena_high = 1;
    g.arena_free_head = 0;

    g.main_arena = arena_new(BAMM_ARENA_MAIN, "main");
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
    for (uint32_t i = 1; i < g.arena_high; i++) {
        if (!g.arena_slots[i].alive) continue;
        bamm_arena *a = g.arena_slots[i].arena;
        if (a) arena_destroy(a);
    }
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
    entry_chunks_free();
    if (g.arena_slots)
        sys_free(g.arena_slots,
                 checked_mul(g.arena_cap, sizeof(bamm_arena_slot)));
    if (g.live_meta_bytes != 0)
        bamm_panic("runtime leak: %zu metadata bytes", g.live_meta_bytes);
    g.initialized = 0;
    memset(&g, 0, sizeof g);
    return clean;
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
    bamm_arena *a = arena_new(BAMM_ARENA_NAMED, name);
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
    require_init();
    (void)name;
    bamm_arena *a = current_target();
    size_t ckpt_used = a->used;
    context_push(BAMM_CTX_SUBARENA, a, a->id, BAMM_HANDLE_NONE);
    bamm_context *c = &g.contexts[g.context_len - 1];
    c->ckpt_used = ckpt_used;
    c->ckpt_order = g.next_order;
    return a->id;
}


bamm_arena_id bamm_outer_arena(bamm_arena_id dest) {
    require_init();
    bamm_arena *a = arena_required(dest, "outer_arena");
    int checkpointed = 0;
    for (size_t i = 0; i < g.context_len; i++) {
        if (g.contexts[i].kind == BAMM_CTX_SUBARENA &&
            g.contexts[i].arena == a) {
            checkpointed = 1;
            break;
        }
    }
    if (!checkpointed) return dest;
    if (!a->side) {
        a->side = arena_new(BAMM_ARENA_SIDE, "outer");
        a->side->parent = a;
    }
    return a->side->id;
}

void bamm_subarena_close(bamm_arena_id id) {
    require_init();
    bamm_context *top = context_top();
    if (!top || top->kind != BAMM_CTX_SUBARENA || top->arena->id != id)
        bamm_panic("subarena_close: not the active subarena");
    bamm_arena *a = top->arena;
    invalidate_handles_after(a, top->ckpt_order, NULL);
    arena_rewind(a, top->ckpt_used);
    context_pop();
}

void bamm_owner_ensure_storage(bamm_handle owner) {
    require_init();
    bamm_handle_entry *e = entry_required(owner, "owner_ensure_storage");
    if (e->storage) return;
    if (e->kind != BAMM_KIND_OWNER && !entry_is_local(e))
        bamm_panic("owner_ensure_storage: value is not owning");
    bamm_arena *storage = arena_new(BAMM_ARENA_STORAGE, "storage");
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
    if (dest) return owning ? bamm_alloc_owner_in(dest, size, align)
                            : bamm_alloc_in(dest, size, align);
    if (!slot || check_align(align) > 8) bamm_panic("invalid local storage");
    bamm_handle_entry *e = slot;
    *e = (bamm_handle_entry){
        .base = (uint8_t *)(e + 1), .size = size, .align = align,
        .serial = ++g.next_order, .alive = 1, .scope = scope,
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
    return alloc_entry_in(current_target(), size, align, BAMM_KIND_RAW);
}

bamm_handle bamm_alloc_owner(size_t size, size_t align) {
    require_init();
    return alloc_owner_in(current_target(), size, align, BAMM_KIND_OWNER);
}

bamm_handle bamm_alloc_in(bamm_arena_id dest, size_t size, size_t align) {
    require_init();
    bamm_arena *a = arena_required(dest, "alloc_in");
    return alloc_entry_in(a, size, align, BAMM_KIND_RAW);
}

bamm_handle bamm_alloc_array_in(bamm_arena_id dest, size_t count,
                                size_t elem_size, size_t align) {
    return bamm_alloc_in(dest, checked_mul(count, elem_size), align);
}

bamm_handle bamm_alloc_owner_in(bamm_arena_id dest, size_t size, size_t align) {
    require_init();
    bamm_arena *a = arena_required(dest, "alloc_owner_in");
    return alloc_owner_in(a, size, align, BAMM_KIND_OWNER);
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
    bamm_handle out = alloc_entry_in(a, size, align, BAMM_KIND_RAW);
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
    bamm_handle out = alloc_entry_in(a, size, align, kind);
    bamm_handle_entry *oe = entry_required(out, "transmute");
    if (size != 0) {
        bamm_handle_entry *cur = entry_required(src, "transmute");
        move_bytes(oe->base, cur->base, size);
    }
    oe->storage = storage;
    if (storage) {
        unlink_storage(storage);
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
        bamm_handle out = alloc_entry_in(a, size, align, BAMM_KIND_RAW);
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

typedef struct bamm_clone_map {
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

bamm_handle bamm_escape(bamm_handle value) {
    require_init();
    bamm_handle_entry *se = entry_required(value, "escape");
    if (entry_is_local(se) || se->region == NULL)
        bamm_panic("escape: value is not allocated in an arena");
    bamm_context *top = context_top();
    if (!top || top->kind != BAMM_CTX_SUBARENA)
        bamm_panic("escape: not inside a subarena");
    bamm_arena *sub = top->arena;
    if (se->region != sub || se->order <= top->ckpt_order)
        bamm_panic("escape: value is not allocated in the active subarena");
    if (se->storage && se->storage == sub)
        bamm_panic("escape: parent target is the value's own storage");
    size_t size = se->size;
    size_t align = se->align;
    int kind = se->kind;
    size_t old_off = (size_t)((uintptr_t)se->base - (uintptr_t)sub->base);
    bamm_arena *storage = se->storage;
    size_t ckpt_used = top->ckpt_used;
    size_t old_used = sub->used;
    BAMM_ASSERT(old_off <= old_used && size <= old_used - old_off,
                "escaped value outside subarena range");
    invalidate_handles_after(sub, top->ckpt_order, se);

    // Rewind to the checkpoint before placing the escaped header. The
    // destination fits inside the old used range, so no growth/syscall.
    sub->used = ckpt_used;
    bamm_handle out = alloc_entry_in(sub, size, align, kind);
    bamm_handle_entry *oe = entry_required(out, "escape");
    size_t dest_off = (size_t)((uintptr_t)oe->base - (uintptr_t)sub->base);
    if (dest_off > ckpt_used)
        memset(sub->base + ckpt_used, 0, dest_off - ckpt_used);
    move_bytes(sub->base + dest_off, sub->base + old_off, size);
    if (sub->used < old_used)
        memset(sub->base + sub->used, 0, old_used - sub->used);
    oe->storage = storage;
    if (storage) {
        unlink_storage(storage);
        storage->owner = out;
    }
    se = entry_required(value, "escape");
    se->storage = NULL;
    entry_free(se);
    context_pop();
    return out;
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
    bamm_handle h = bamm_alloc_in(dest, bytes, 1);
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
    bamm_handle out_handle = alloc_entry_in(a, bytes, elem_align, BAMM_KIND_RAW);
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
    arena_required(dest, "format");
    size_t total = 0;
    for (size_t i = 0; i < count; i++)
        total = checked_add(total, format_piece_len(&pieces[i]));
    bamm_handle h = bamm_alloc_in(dest, total, 1);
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
