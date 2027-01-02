#define _GNU_SOURCE
#include "bamm.h"

#include <fcntl.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

static int failures = 0;

static int same_handle(bamm_handle a, bamm_handle b) {
    return a.entry == b.entry && a.serial == b.serial;
}

static int is_none(bamm_handle h) {
    return h.entry == NULL && h.serial == 0;
}

#define CHECK(cond)                                                            \
    do {                                                                       \
        if (!(cond)) {                                                         \
            fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #cond);   \
            failures++;                                                        \
        }                                                                      \
    } while (0)

static void check_clean(const char *where) {
    bamm_stats st;
    int clean = bamm_leak_check(&st);
    if (!clean || st.open_contexts != 0 || st.orphan_storages != 0 ||
        st.live_arenas != 1 || st.live_handles != 0 || st.live_bytes != 0 ||
        st.storage_arenas != 0) {
        fprintf(stderr,
                "FAIL %s: clean=%d arenas=%zu handles=%zu bytes=%zu "
                "contexts=%zu storages=%zu orphans=%zu\n",
                where, clean, st.live_arenas, st.live_handles, st.live_bytes,
                st.open_contexts, st.storage_arenas, st.orphan_storages);
        failures++;
    }
}

static void trap_dead_handle(void) {
    bamm_handle h = bamm_alloc(8, 4);
    bamm_invalidate(h);
    (void)bamm_handle_at(h, 0, 1);
}

static void trap_bounds(void) {
    bamm_handle h = bamm_alloc(16, 8);
    (void)bamm_handle_at(h, 15, 2);
}

static void trap_stale_serial(void) {
    bamm_handle old = bamm_alloc(8, 8);
    bamm_invalidate(old);
    bamm_handle fresh = bamm_alloc(8, 8);
    (void)fresh;
    (void)bamm_handle_size(old);
}

static void trap_copy_owning(void) {
    bamm_handle s = bamm_alloc_owner(8, 8);
    (void)bamm_copy(s, bamm_main_arena());
}

static void trap_clone_owning(void) {
    bamm_handle s = bamm_alloc_owner(8, 8);
    (void)bamm_clone(s, bamm_main_arena());
}

static void trap_deep_owning(void) {
    bamm_handle s = bamm_alloc_owner(8, 8);
    (void)bamm_transmute_deep(s, bamm_main_arena());
}

static void trap_escape_outside(void) {
    bamm_handle h = bamm_alloc(4, 4);
    (void)bamm_escape(h);
}

static void trap_slice_bounds(void) {
    bamm_handle h = bamm_alloc(8, 4);
    bamm_slice s;
    bamm_slice_all(h, 4, &s);
    (void)bamm_slice_at(&s, 4, 2);
}

enum {
    TEST_KIND_STACK = 2,
    TEST_KIND_STATIC = 3
};

typedef union {
    max_align_t align;
    uint8_t bytes[88];
} test_entry_buf;

// Simulate preinitialized entries independently of the QBE initializer.
typedef struct test_entry {
    uint8_t *base;
    size_t size;
    uint64_t serial;
    void *region;
    uint8_t alive;
    uint8_t kind;
    uint8_t pad[6];
    void *scope;
    uint64_t scope_gen;
    void *storage;
    size_t align;
    void *cleanup;
    uint64_t pad2;
} test_entry;

static bamm_handle test_local_handle(test_entry_buf *buf, void *base,
                                     size_t size, size_t align, uint8_t kind) {
    CHECK(sizeof(test_entry) == sizeof(buf->bytes));
    test_entry e;
    memset(&e, 0, sizeof e);
    e.base = base;
    e.size = size;
    e.serial = 1;
    e.alive = 1;
    e.kind = kind;
    e.align = align;
    memcpy(buf->bytes, &e, sizeof e);
    return (bamm_handle){ (bamm_handle_entry *)buf->bytes, 1 };
}

static void trap_local_append(void) {
    int32_t buf[2] = {1, 2};
    test_entry_buf storage;
    bamm_handle h = test_local_handle(&storage, buf, sizeof buf, 4,
                                      TEST_KIND_STACK);
    bamm_slice s;
    bamm_slice_all(h, sizeof(int32_t), &s);
    int32_t next = 3;
    bamm_slice out;
    bamm_slice_append(&s, &next, sizeof next, 4, &out);
}

static void trap_local_escape(void) {
    _Alignas(8) uint8_t slot[96];
    void *scope = NULL;
    bamm_subarena_open("local-escape");
    bamm_handle h = bamm_local_init(slot, 8, 8, 0, &scope, 0);
    (void)bamm_escape(h);
}

static void expect_trap(void (*fn)(void), const char *name) {
    fflush(NULL);
    pid_t pid = fork();
    if (pid < 0) {
        perror("fork");
        failures++;
        return;
    }
    if (pid == 0) {
        int fd = open("/dev/null", O_WRONLY);
        if (fd >= 0) {
            dup2(fd, 2);
            close(fd);
        }
        fn();
        _exit(0);
    }
    int status = 0;
    if (waitpid(pid, &status, 0) < 0) {
        perror("waitpid");
        failures++;
        return;
    }
    if (!WIFSIGNALED(status) || WTERMSIG(status) != SIGABRT) {
        fprintf(stderr, "FAIL trap %s: expected SIGABRT, status=0x%x\n", name,
                status);
        failures++;
    }
}

static void test_reserve_commit(void) {
    size_t page = (size_t)sysconf(_SC_PAGESIZE);
    bamm_stats base;
    bamm_stats_get(&base);
    CHECK(base.arena_bytes == (size_t)16 * 1024 * 1024);
    CHECK(base.committed_bytes == 0);

    bamm_arena_id a = bamm_arena_open("reserve");
    bamm_stats open;
    bamm_stats_get(&open);
    CHECK(open.arena_bytes == base.arena_bytes + (size_t)16 * 1024 * 1024);
    CHECK(open.committed_bytes == base.committed_bytes);

    bamm_handle h = bamm_alloc(250, 1);
    bamm_stats allocated;
    bamm_stats_get(&allocated);
    CHECK(allocated.arena_bytes == open.arena_bytes);
    CHECK(allocated.committed_bytes >= base.committed_bytes + page);
    CHECK(allocated.committed_bytes <= (size_t)16 * 1024 * 1024);

    bamm_arena_id sub = bamm_subarena_open("reserve-sub");
    CHECK(sub == a);
    bamm_handle throwaway = bamm_alloc(64, 8);
    bamm_subarena_close(sub);
    CHECK(!bamm_handle_is_alive(throwaway));
    bamm_stats closed_sub;
    bamm_stats_get(&closed_sub);
    CHECK(closed_sub.arena_bytes == open.arena_bytes);
    CHECK(closed_sub.committed_bytes == allocated.committed_bytes);

    bamm_invalidate(h);
    bamm_arena_close(a);
    bamm_stats after;
    bamm_stats_get(&after);
    CHECK(after.arena_bytes == base.arena_bytes);
    CHECK(after.committed_bytes == base.committed_bytes);
    check_clean("reserve_commit");
}

static void test_growth(void) {
    bamm_stats before;
    bamm_stats_get(&before);
    bamm_arena_id a = bamm_arena_open("growth");
    bamm_stats open;
    bamm_stats_get(&open);
    CHECK(open.arena_bytes == before.arena_bytes + (size_t)16 * 1024 * 1024);

    size_t big = 15u * 1024u * 1024u;
    bamm_handle anchor = bamm_alloc(big, 65536);
    CHECK(((uintptr_t)bamm_handle_at(anchor, 0, 0) % 65536) == 0);
    uint64_t marker = UINT64_C(0xabcdef0123456789);
    bamm_handle_write(anchor, 0, &marker, sizeof marker);
    bamm_handle_write(anchor, big - sizeof marker, &marker, sizeof marker);

    bamm_handle push = bamm_alloc(2u * 1024u * 1024u, 8);
    CHECK(bamm_handle_is_alive(anchor));
    CHECK(bamm_handle_is_alive(push));
    CHECK(((uintptr_t)bamm_handle_at(anchor, 0, 0) % 65536) == 0);
    uint64_t got = 0;
    bamm_handle_read(anchor, 0, &got, sizeof got);
    CHECK(got == marker);
    got = 0;
    bamm_handle_read(anchor, big - sizeof marker, &got, sizeof got);
    CHECK(got == marker);

    bamm_stats grown;
    bamm_stats_get(&grown);
    CHECK(grown.arena_bytes == open.arena_bytes + (size_t)16 * 1024 * 1024);
    CHECK(grown.committed_bytes >= open.committed_bytes + big);

    uint64_t push_marker = UINT64_C(0x13579bdf2468ace0);
    bamm_handle_write(push, 0, &push_marker, sizeof push_marker);
    got = 0;
    bamm_handle_read(push, 0, &got, sizeof got);
    CHECK(got == push_marker);

    bamm_invalidate(anchor);
    bamm_invalidate(push);
    bamm_arena_close(a);
    bamm_stats after;
    bamm_stats_get(&after);
    CHECK(after.arena_bytes == before.arena_bytes);
    CHECK(after.committed_bytes == before.committed_bytes);
    check_clean("growth");
}

static void test_handles(void) {
    CHECK(is_none(BAMM_HANDLE_NONE));
    CHECK(!bamm_handle_is_alive(BAMM_HANDLE_NONE));
    bamm_handle h = bamm_alloc(16, 8);
    CHECK(!is_none(h));
    CHECK(bamm_handle_is_alive(h));
    CHECK(bamm_handle_size(h) == 16);
    uint8_t *p = bamm_handle_at(h, 0, 16);
    CHECK(p != NULL);
    CHECK(((uintptr_t)p % 8) == 0);
    uint64_t v = UINT64_C(0x1122334455667788);
    bamm_handle_write(h, 4, &v, sizeof v);
    uint64_t r = 0;
    bamm_handle_read(h, 4, &r, sizeof r);
    CHECK(r == v);
    bamm_invalidate(h);
    CHECK(!bamm_handle_is_alive(h));

    bamm_handle z = bamm_alloc(0, 1);
    CHECK(!is_none(z));
    CHECK(bamm_handle_is_alive(z));
    CHECK(bamm_handle_size(z) == 0);
    CHECK(bamm_handle_at(z, 0, 0) != NULL);
    bamm_invalidate(z);
    check_clean("handles");
}

static void test_entry_chunks(void) {
    enum { COUNT = 1500 };
    bamm_handle handles[COUNT];
    for (int i = 0; i < COUNT; i++) {
        handles[i] = bamm_alloc(8, 8);
        uint64_t v = (uint64_t)i * 3 + 1;
        bamm_handle_write(handles[i], 0, &v, sizeof v);
    }
    bamm_stats st;
    bamm_stats_get(&st);
    CHECK(st.live_handles == COUNT);
    CHECK(st.live_bytes == COUNT * 8);
    for (int i = 0; i < COUNT; i++) {
        CHECK(bamm_handle_is_alive(handles[i]));
        uint64_t v = 0;
        bamm_handle_read(handles[i], 0, &v, sizeof v);
        CHECK(v == (uint64_t)i * 3 + 1);
    }
    bamm_handle old = handles[COUNT - 1];
    for (int i = 0; i < COUNT; i += 2) bamm_invalidate(handles[i]);
    bamm_stats_get(&st);
    CHECK(st.live_handles == COUNT / 2);
    CHECK(st.live_bytes == (COUNT / 2) * 8);
    bamm_handle fresh[COUNT / 2];
    for (int i = 0; i < COUNT / 2; i++) {
        fresh[i] = bamm_alloc(4, 4);
        CHECK(!same_handle(fresh[i], handles[i * 2]));
        CHECK(!bamm_handle_is_alive(handles[i * 2]));
    }
    CHECK(!same_handle(old, fresh[COUNT / 2 - 1]));
    for (int i = 0; i < COUNT / 2; i++) bamm_invalidate(fresh[i]);
    for (int i = 1; i < COUNT; i += 2) bamm_invalidate(handles[i]);
    check_clean("entry_chunks");
}

static void test_arena_entries(void) {
    enum { COUNT = 1200 };
    bamm_arena_id a = bamm_arena_open("many-entries");
    bamm_handle handles[COUNT];
    for (int i = 0; i < COUNT; i++) {
        handles[i] = bamm_alloc(16, 8);
        uint64_t v = (uint64_t)i;
        bamm_handle_write(handles[i], 0, &v, sizeof v);
    }
    bamm_stats st;
    bamm_stats_get(&st);
    CHECK(st.live_handles == COUNT);
    CHECK(st.live_bytes == COUNT * 16);
    CHECK(st.live_arenas == 2);
    bamm_arena_close(a);
    bamm_stats_get(&st);
    CHECK(st.live_handles == 0);
    CHECK(st.live_bytes == 0);
    CHECK(st.live_arenas == 1);
    for (int i = 0; i < COUNT; i++) CHECK(!bamm_handle_is_alive(handles[i]));
    bamm_handle reused[COUNT];
    for (int i = 0; i < COUNT; i++) {
        reused[i] = bamm_alloc(16, 8);
        CHECK(!same_handle(reused[i], handles[i]));
        CHECK(!bamm_handle_is_alive(handles[i]));
        CHECK(bamm_handle_is_alive(reused[i]));
    }
    for (int i = 0; i < COUNT; i++) bamm_invalidate(reused[i]);
    check_clean("arena_entries");
}

static void trace_links(void *ctx, const void *bytes, size_t size) {
    CHECK(size % sizeof(bamm_handle) == 0);
    for (size_t off = 0; off < size; off += sizeof(bamm_handle))
        bamm_trace_child(ctx, (const uint8_t *)bytes + off, trace_links);
}

static void test_deep_escape(void) {
    bamm_arena_id a = bamm_arena_open("deep");
    bamm_handle old = bamm_alloc(3, 1);
    bamm_subarena_open("scratch");
    bamm_handle garbage = bamm_alloc_owner(1, 1);
    bamm_handle dead = bamm_alloc_in(bamm_owner_storage(garbage), 9, 1);
    bamm_handle leaf = bamm_alloc(0, 64);
    bamm_handle child = bamm_alloc(2 * sizeof(bamm_handle), 16);
    for (int i = 0; i < 1100; ++i) (void)bamm_alloc(1, 1);
    bamm_handle owner = bamm_alloc_owner(sizeof(bamm_handle), 32);
    bamm_arena_id storage = bamm_owner_storage(owner);
    bamm_handle owned = bamm_alloc_in(storage, sizeof(bamm_handle), 8);
    bamm_handle unused = bamm_alloc_owner_in(storage, 8, 8);
    bamm_handle orphan = bamm_alloc_in(bamm_owner_storage(unused), 8, 8);
    void *owned_base = bamm_handle_at(owned, 0, 0);
    bamm_handle root = bamm_alloc(3 * sizeof(bamm_handle), 8);
    bamm_handle refs[] = {owner, owner, old};
    bamm_handle back[] = {root, leaf};
    bamm_handle_write(root, 0, refs, sizeof refs);
    bamm_handle_write(owner, 0, &owned, sizeof owned);
    bamm_handle_write(owned, 0, &child, sizeof child);
    bamm_handle_write(child, 0, back, sizeof back);
    bamm_handle tail = bamm_alloc(1, 1);

    CHECK(same_handle(root, bamm_escape_deep(root, trace_links)));
    CHECK(!bamm_handle_is_alive(garbage) && !bamm_handle_is_alive(dead));
    CHECK(!bamm_handle_is_alive(tail));
    CHECK(bamm_owner_storage(owner) == storage);
    CHECK(owned_base == bamm_handle_at(owned, 0, 0));
    CHECK(!bamm_handle_is_alive(unused) && !bamm_handle_is_alive(orphan));
    CHECK((uintptr_t)bamm_handle_at(leaf, 0, 0) % 64 == 0);
    CHECK((uintptr_t)bamm_handle_at(child, 0, 0) % 16 == 0);
    CHECK((uintptr_t)bamm_handle_at(owner, 0, 0) % 32 == 0);
    CHECK((uint8_t *)bamm_handle_at(root, 0, 0) - (uint8_t *)bamm_handle_at(old, 0, 0) < 256);
    bamm_stats stats;
    bamm_stats_get(&stats);
    CHECK(stats.live_handles == 6 && stats.live_bytes == 3 + 7 * sizeof(bamm_handle));
    CHECK(stats.storage_arenas == 1 && stats.open_contexts == 1);
    for (int i = 0; i < 1200; ++i) (void)bamm_alloc(4, 4);
    CHECK(!bamm_handle_is_alive(tail));
    bamm_handle got[3];
    bamm_handle_read(root, 0, got, sizeof got);
    CHECK(memcmp(got, refs, sizeof refs) == 0);
    bamm_handle_read(child, 0, got, sizeof back);
    CHECK(memcmp(got, back, sizeof back) == 0);
    bamm_subarena_open("again");
    bamm_handle discard = bamm_alloc(1, 1);
    CHECK(same_handle(root, bamm_escape_deep(root, trace_links)));
    CHECK(!bamm_handle_is_alive(discard));
    bamm_subarena_open("older");
    CHECK(same_handle(old, bamm_escape(old)));
    bamm_arena_close(a);
    CHECK(!bamm_handle_is_alive(owned));
    check_clean("deep_escape");
}

static void test_deep_escape_worklist(void) {
    bamm_arena_id arena = bamm_arena_open("worklist");
    bamm_subarena_open("many");
    enum { WIDTH = 100, DEPTH = 20000 };
    bamm_handle root = bamm_alloc(WIDTH * sizeof(bamm_handle), 8);
    bamm_handle link = root;
    for (size_t i = 0; i < DEPTH; ++i) {
        bamm_handle entry = bamm_alloc(sizeof link, 8);
        bamm_handle_write(entry, 0, &link, sizeof link);
        link = entry;
        if (i >= DEPTH - WIDTH)
            bamm_handle_write(root, (i + WIDTH - DEPTH) * sizeof link, &link, sizeof link);
    }
    CHECK(same_handle(root, bamm_escape_deep(root, trace_links)));
    (void)bamm_alloc(sizeof link, 8);
    for (size_t i = 0; i < DEPTH; ++i) bamm_handle_read(link, 0, &link, sizeof link);
    CHECK(same_handle(link, root));
    bamm_arena_id target = bamm_arena_open("worklist-destination");
    bamm_handle moved = bamm_transmute_graph(root, target, trace_links);
    CHECK(!bamm_handle_is_alive(root));
    bamm_handle_read(moved, (WIDTH - 1) * sizeof link, &link, sizeof link);
    for (size_t i = 0; i < DEPTH; ++i) bamm_handle_read(link, 0, &link, sizeof link);
    CHECK(same_handle(link, moved));
    bamm_arena_close(target);
    bamm_arena_close(arena);
    check_clean("escape_worklist");
}

static void test_escape_overlap(void) {
    bamm_arena_id a = bamm_arena_open("overlap");
    bamm_subarena_open("outer");
    bamm_subarena_open("inner");
    bamm_handle dead = bamm_alloc(1, 1);
    bamm_handle first = bamm_alloc(2 * sizeof(bamm_handle), 8);
    bamm_handle second = bamm_alloc(sizeof(bamm_handle), 8);
    bamm_handle pair[] = {second, first};
    bamm_handle_write(first, 0, pair, sizeof pair);
    bamm_handle_write(second, 0, &first, sizeof first);
    CHECK(same_handle(second, bamm_escape_deep(second, trace_links)));
    CHECK(same_handle(first, bamm_escape_deep(first, trace_links)));
    CHECK(!bamm_handle_is_alive(dead));
    CHECK(same_handle(second, *(bamm_handle *)bamm_handle_at(first, 0, sizeof first)));
    CHECK(same_handle(first, *(bamm_handle *)bamm_handle_at(second, 0, sizeof first)));
    bamm_arena_close(a);
    check_clean("escape_overlap");
}

static void test_escape_retract(void) {
    bamm_handle before = bamm_alloc(16, 8);
    uint8_t *before_p = bamm_handle_at(before, 0, 0);
    bamm_stats before_stats;
    bamm_stats_get(&before_stats);

    bamm_arena_id sub = bamm_subarena_open("retract");
    CHECK(bamm_current_arena() == sub);
    bamm_handle throwaway = bamm_alloc(256, 8);
    bamm_handle escaping = bamm_alloc(24, 8);
    uint64_t marker = UINT64_C(0xfeedface12345678);
    bamm_handle_write(escaping, 0, &marker, sizeof marker);

    bamm_handle moved = bamm_escape(escaping);
    uint8_t *moved_p = bamm_handle_at(moved, 0, 0);
    CHECK(bamm_current_arena() == bamm_main_arena());
    CHECK(same_handle(escaping, moved));
    CHECK(!bamm_handle_is_alive(throwaway));
    CHECK(moved_p == before_p + 16);
    uint64_t got = 0;
    bamm_handle_read(moved, 0, &got, sizeof got);
    CHECK(got == marker);

    bamm_handle after = bamm_alloc(8, 8);
    CHECK((uint8_t *)bamm_handle_at(after, 0, 0) == moved_p + 24);
    bamm_stats after_stats;
    bamm_stats_get(&after_stats);
    CHECK(after_stats.live_arenas == 1);
    CHECK(after_stats.arena_bytes == before_stats.arena_bytes);
    CHECK(after_stats.live_handles == 3);
    bamm_invalidate(before);
    bamm_invalidate(moved);
    bamm_invalidate(after);
    check_clean("escape_retract");
}

static void test_subarena_inline(void) {
    bamm_arena_id parent = bamm_current_arena();
    bamm_stats before;
    bamm_stats_get(&before);
    bamm_handle anchor = bamm_alloc(16, 8);
    uint8_t *anchor_p = bamm_handle_at(anchor, 0, 0);

    bamm_arena_id outer_id = bamm_subarena_open("outer");
    CHECK(outer_id == parent);
    CHECK(bamm_current_arena() == parent);
    bamm_stats open_stats;
    bamm_stats_get(&open_stats);
    CHECK(open_stats.live_arenas == before.live_arenas);
    CHECK(open_stats.open_contexts == 1);
    bamm_handle outer = bamm_alloc(16, 8);
    uint8_t *outer_p = bamm_handle_at(outer, 0, 0);
    CHECK(outer_p == anchor_p + 16);
    bamm_handle outer_dead = bamm_alloc(16, 8);

    bamm_subarena_open("inner");
    bamm_handle inner = bamm_alloc(16, 8);
    uint8_t *inner_p = bamm_handle_at(inner, 0, 0);
    CHECK(inner_p == anchor_p + 48);
    bamm_handle moved = bamm_escape(inner);
    CHECK(same_handle(inner, moved));
    CHECK(bamm_handle_is_alive(outer));
    CHECK(bamm_handle_is_alive(outer_dead));
    CHECK(bamm_handle_is_alive(moved));
    CHECK(bamm_handle_at(moved, 0, 0) == (void *)inner_p);
    CHECK(bamm_current_arena() == parent);

    bamm_handle after_inner = bamm_alloc(8, 8);
    CHECK((uint8_t *)bamm_handle_at(after_inner, 0, 0) == inner_p + 16);
    bamm_subarena_close(outer_id);
    CHECK(!bamm_handle_is_alive(outer));
    CHECK(!bamm_handle_is_alive(outer_dead));
    CHECK(!bamm_handle_is_alive(moved));
    CHECK(!bamm_handle_is_alive(after_inner));
    CHECK(bamm_handle_is_alive(anchor));
    CHECK(bamm_current_arena() == parent);

    bamm_handle reused = bamm_alloc(16, 8);
    CHECK(bamm_handle_at(reused, 0, 0) == (void *)outer_p);
    bamm_invalidate(anchor);
    bamm_invalidate(reused);
    check_clean("subarena_inline");
}

static void test_arena_scopes(void) {
    bamm_arena_id main_id = bamm_main_arena();
    CHECK(bamm_current_arena() == main_id);
    bamm_arena_id a = bamm_arena_open("local");
    CHECK(a != BAMM_ARENA_NONE);
    CHECK(bamm_current_arena() == a);
    bamm_handle h1 = bamm_alloc(8, 8);
    uint64_t v = 7;
    bamm_handle_write(h1, 0, &v, sizeof v);

    bamm_stats st;
    CHECK(bamm_leak_check(&st) == 0);
    CHECK(st.open_contexts == 1);
    CHECK(st.live_arenas == 2);

    bamm_arena_id inner = bamm_arena_open("inner");
    CHECK(bamm_current_arena() == inner);
    bamm_handle h2 = bamm_alloc(8, 8);
    CHECK(bamm_handle_is_alive(h2));
    bamm_arena_close(inner);
    CHECK(!bamm_handle_is_alive(h2));
    CHECK(bamm_handle_is_alive(h1));
    CHECK(bamm_current_arena() == a);

    bamm_arena_close(a);
    CHECK(!bamm_handle_is_alive(h1));
    CHECK(bamm_current_arena() == main_id);
    check_clean("arena_scopes");
}

static void test_subarena_and_escape(void) {
    bamm_handle outer = bamm_alloc(8, 8);
    uint64_t ov = 123;
    bamm_handle_write(outer, 0, &ov, sizeof ov);

    bamm_arena_id sub = bamm_subarena_open("scratch");
    CHECK(bamm_current_arena() == sub);
    bamm_handle killed = bamm_alloc(16, 8);
    bamm_handle s = bamm_alloc_owner(8, 8);
    bamm_arena_id tied = bamm_owner_storage(s);
    bamm_using_open(s);
    bamm_handle payload = bamm_alloc(7, 1);
    bamm_handle_write(payload, 0, "escaped", 7);
    bamm_using_close();
    bamm_handle escaped = bamm_escape(s);
    CHECK(same_handle(s, escaped));
    CHECK(bamm_handle_is_alive(escaped));
    CHECK(!bamm_handle_is_alive(killed));
    CHECK(bamm_handle_is_alive(payload));
    CHECK(bamm_owner_storage(escaped) == tied);
    CHECK(bamm_current_arena() == bamm_main_arena());
    uint8_t escaped_bytes[7];
    bamm_handle_read(payload, 0, escaped_bytes, sizeof escaped_bytes);
    CHECK(memcmp(escaped_bytes, "escaped", 7) == 0);

    bamm_invalidate(escaped);
    CHECK(!bamm_handle_is_alive(escaped));
    CHECK(!bamm_handle_is_alive(payload));

    bamm_handle raw = bamm_alloc(8, 8);
    bamm_handle raw_outer = bamm_alloc(8, 8);
    (void)raw_outer;
    bamm_arena_id sub2 = bamm_subarena_open("raw-escape");
    uint64_t rv = 456;
    bamm_handle src = bamm_alloc(8, 8);
    bamm_handle_write(src, 0, &rv, sizeof rv);
    bamm_handle moved = bamm_escape(src);
    CHECK(same_handle(src, moved));
    CHECK(bamm_current_arena() == bamm_main_arena());
    uint64_t got = 0;
    bamm_handle_read(moved, 0, &got, sizeof got);
    CHECK(got == rv);
    (void)raw;
    (void)sub2;

    bamm_arena_id sub3 = bamm_subarena_open("scratch2");
    bamm_handle t = bamm_alloc_owner(8, 8);
    bamm_using_open(t);
    bamm_handle tb = bamm_alloc(4, 1);
    bamm_using_close();
    bamm_subarena_close(sub3);
    CHECK(!bamm_handle_is_alive(t));
    CHECK(!bamm_handle_is_alive(tb));

    bamm_handle escaped_owner = bamm_alloc_owner(8, 8);
    bamm_arena_id storage = bamm_owner_storage(escaped_owner);
    bamm_using_open(escaped_owner);
    bamm_handle inner = bamm_alloc(8, 8);
    uint64_t iv = 999;
    bamm_handle_write(inner, 0, &iv, sizeof iv);
    bamm_using_close();
    bamm_arena_id sub4 = bamm_subarena_open("owner-escape");
    bamm_handle owner_in_sub = bamm_alloc_owner(8, 8);
    bamm_arena_id owner_storage = bamm_owner_storage(owner_in_sub);
    bamm_using_open(owner_in_sub);
    bamm_handle owner_data = bamm_alloc(8, 8);
    bamm_handle_write(owner_data, 0, &iv, sizeof iv);
    bamm_using_close();
    bamm_handle moved_owner = bamm_escape(owner_in_sub);
    CHECK(same_handle(owner_in_sub, moved_owner));
    CHECK(bamm_handle_is_alive(owner_data));
    CHECK(bamm_owner_storage(moved_owner) == owner_storage);
    bamm_using_open(moved_owner);
    CHECK(bamm_current_arena() == owner_storage);
    bamm_using_close();
    bamm_invalidate(moved_owner);
    CHECK(!bamm_handle_is_alive(owner_data));
    (void)sub4;
    (void)storage;
    bamm_invalidate(escaped_owner);
    CHECK(!bamm_handle_is_alive(inner));
    bamm_invalidate(outer);
    bamm_invalidate(raw);
    bamm_invalidate(raw_outer);
    bamm_invalidate(moved);
    check_clean("subarena_and_escape");
}

static void test_destination_scope(void) {
    bamm_arena_id named = bamm_arena_open("dest-outer");
    CHECK(bamm_current_arena() == named);
    bamm_handle kept = bamm_alloc(8, 8);
    uint64_t kv = 111;
    bamm_handle_write(kept, 0, &kv, sizeof kv);

    bamm_arena_id other = bamm_arena_open("dest-other");
    bamm_arena_id sub = bamm_subarena_open("dest-inner");
    CHECK(sub == other);
    bamm_handle written = bamm_alloc_in(named, 8, 8);
    uint64_t ev = 222;
    bamm_handle_write(written, 0, &ev, sizeof ev);
    bamm_handle inner = bamm_alloc(8, 8);
    bamm_subarena_close(sub);
    bamm_arena_close(other);

    CHECK(bamm_current_arena() == named);
    CHECK(!bamm_handle_is_alive(inner));
    CHECK(bamm_handle_is_alive(kept));
    CHECK(bamm_handle_is_alive(written));
    uint64_t got = 0;
    bamm_handle_read(written, 0, &got, sizeof got);
    CHECK(got == ev);
    CHECK(bamm_handle_region(written) == named);

    bamm_arena_close(named);
    CHECK(!bamm_handle_is_alive(written));
    CHECK(!bamm_handle_is_alive(kept));
    check_clean("destination_scope");
}

static void test_storage_birth_scope(void) {
    _Alignas(8) uint8_t slot[96];
    void *scope = NULL;
    bamm_handle local_owner = bamm_local_init(slot, 8, 8, 0, &scope, 1);
    CHECK(bamm_owner_storage(local_owner) == BAMM_ARENA_NONE);

    bamm_arena_id sub = bamm_subarena_open("storage-inner");
    bamm_owner_ensure_storage(local_owner);
    bamm_arena_id storage = bamm_owner_storage(local_owner);
    CHECK(storage != BAMM_ARENA_NONE);
    bamm_using_open(local_owner);
    bamm_handle payload = bamm_alloc(4, 1);
    bamm_handle_write(payload, 0, "keep", 4);
    bamm_using_close();
    bamm_subarena_close(sub);

    CHECK(bamm_handle_is_alive(local_owner));
    CHECK(bamm_owner_storage(local_owner) == storage);
    CHECK(bamm_handle_is_alive(payload));
    char got[4];
    bamm_handle_read(payload, 0, got, sizeof got);
    CHECK(memcmp(got, "keep", 4) == 0);
    bamm_scope_end(&scope);
    CHECK(scope == NULL);
    CHECK(!bamm_handle_is_alive(local_owner));
    CHECK(!bamm_handle_is_alive(payload));
    check_clean("storage_birth_scope_local");

    bamm_handle owner = bamm_alloc_owner(8, 8);
    bamm_arena_id tied = bamm_owner_storage(owner);
    bamm_handle outer_val = bamm_alloc(8, 8);
    sub = bamm_subarena_open("storage-inner-2");
    bamm_using_open(owner);
    bamm_handle inner_val = bamm_alloc(8, 8);
    uint64_t v = 333;
    bamm_handle_write(inner_val, 0, &v, sizeof v);
    bamm_using_close();
    bamm_subarena_close(sub);

    CHECK(bamm_handle_is_alive(owner));
    CHECK(bamm_handle_is_alive(outer_val));
    CHECK(bamm_handle_is_alive(inner_val));
    CHECK(bamm_owner_storage(owner) == tied);
    uint64_t gotv = 0;
    bamm_handle_read(inner_val, 0, &gotv, sizeof gotv);
    CHECK(gotv == v);
    bamm_invalidate(owner);
    CHECK(!bamm_handle_is_alive(inner_val));
    bamm_invalidate(outer_val);
    check_clean("storage_birth_scope_arena");
}

#ifdef BAMM_TEST
extern size_t bamm_test_entry_visits, bamm_test_arena_destroys;
#endif

static void test_checkpoint_close(void) {
    bamm_arena_id a = bamm_arena_open("checkpoint");
    bamm_handle anchor = bamm_alloc(8, 8);
    bamm_subarena_open("many entries");
    bamm_handle first = bamm_alloc(8192, 64);
    uint8_t *old = bamm_handle_at(first, 0, 8192);
    memset(old, 0xa5, 8192);
    for (size_t i = 0; i < 8192; ++i) (void)bamm_alloc(1, 1);
    bamm_handle owner = bamm_alloc_owner(8, 8);
    bamm_handle nested = bamm_alloc_owner_in(bamm_owner_storage(owner), 8, 8);
    bamm_handle leaf = bamm_alloc_in(bamm_owner_storage(nested), 8, 8);
    for (size_t i = 0; i < 32; ++i) (void)bamm_alloc_owner(8, 8);
#ifdef BAMM_TEST
    bamm_test_entry_visits = bamm_test_arena_destroys = 0;
#endif
    bamm_subarena_close(a);
#ifdef BAMM_TEST
    CHECK(bamm_test_entry_visits == 0);
    CHECK(bamm_test_arena_destroys == 0);
#endif
    CHECK(!bamm_handle_is_alive(first) && !bamm_handle_is_alive(owner));
    CHECK(!bamm_handle_is_alive(nested) && !bamm_handle_is_alive(leaf));
    CHECK(bamm_handle_is_alive(anchor));

    // Rewind leaves the pages untouched. Only allocation zeros the payload.
    CHECK(old[0] == 0xa5 && old[8191] == 0xa5);
    bamm_handle fresh = bamm_alloc(8192, 64);
    CHECK(first.entry == fresh.entry && first.serial != fresh.serial);
    CHECK(bamm_handle_at(fresh, 0, 8192) == old);
    uint8_t zeros[8192] = {0};
    CHECK(memcmp(old, zeros, sizeof zeros) == 0);
    CHECK(!bamm_handle_is_alive(leaf));
#if defined(BAMM_TEST) && !defined(BAMM_PROFILE)
    CHECK(bamm_test_arena_destroys == 1);
#endif
    bamm_stats st;
    bamm_stats_get(&st);
#ifdef BAMM_TEST
    CHECK(bamm_test_arena_destroys == 34);
#endif
    CHECK(st.live_handles == 2 && st.live_bytes == 8200);
    CHECK(st.storage_arenas == 0 && st.live_arenas == 2);

    // As each parent is reclaimed, its descendants must stay invalid.
    bamm_subarena_open("storage chain");
    owner = bamm_alloc_owner(8, 8);
    for (size_t i = 1; i < 32; ++i)
        owner = bamm_alloc_owner_in(bamm_owner_storage(owner), 8, 8);
    leaf = bamm_alloc_in(bamm_owner_storage(owner), 8, 8);
    bamm_subarena_close(a);
    for (size_t i = 0; i < 32; ++i) {
        CHECK(!bamm_handle_is_alive(leaf));
        (void)bamm_alloc(1, 1);
    }
    CHECK(!bamm_handle_is_alive(leaf));
    bamm_arena_close(a);
    check_clean("checkpoint_close");
}

static void trap_closed_storage_id(void) {
    bamm_arena_id a = bamm_subarena_open("closed-storage");
    bamm_handle owner = bamm_alloc_owner(8, 8);
    bamm_handle nested = bamm_alloc_owner_in(bamm_owner_storage(owner), 8, 8);
    bamm_arena_id id = bamm_owner_storage(nested);
    bamm_subarena_close(a);
    (void)bamm_alloc_in(id, 8, 8);
}

static void test_flat_escape_overlap(void) {
    bamm_arena_id a = bamm_arena_open("flat-overlap");
    bamm_subarena_open("overlap");
    bamm_handle garbage = bamm_alloc(1, 1);
    uint8_t *dest = bamm_handle_at(garbage, 0, 1);
    uint8_t bytes[257];
    for (size_t i = 0; i < sizeof bytes; ++i) bytes[i] = (uint8_t)i;
    bamm_handle h = bamm_alloc(sizeof bytes, 1);
    bamm_handle_write(h, 0, bytes, sizeof bytes);
    CHECK(same_handle(h, bamm_escape(h)));
    CHECK(!bamm_handle_is_alive(garbage));
    CHECK(bamm_handle_at(h, 0, sizeof bytes) == dest);
    CHECK(memcmp(dest, bytes, sizeof bytes) == 0);
    bamm_arena_close(a);
    check_clean("flat_escape_overlap");
}

static void test_scope_generations(void) {
    enum { CYCLES = 5 };
    bamm_handle old[CYCLES * 2];
    for (int c = 0; c < CYCLES; c++) {
        bamm_arena_id sub = bamm_subarena_open("gen");
        bamm_handle a = bamm_alloc(8, 8);
        bamm_handle b = bamm_alloc(8, 8);
        CHECK(!same_handle(a, b));
        for (int i = 0; i < c * 2; i++)
            CHECK(!bamm_handle_is_alive(old[i]));
        old[c * 2] = a;
        old[c * 2 + 1] = b;
        bamm_subarena_close(sub);
        CHECK(!bamm_handle_is_alive(a));
        CHECK(!bamm_handle_is_alive(b));

        sub = bamm_subarena_open("gen-reuse");
        bamm_handle fresh = bamm_alloc(8, 8);
        CHECK(bamm_handle_is_alive(fresh));
        CHECK(!bamm_handle_is_alive(a));
        CHECK(!bamm_handle_is_alive(b));
        bamm_subarena_close(sub);
        CHECK(!bamm_handle_is_alive(fresh));
    }
    for (int i = 0; i < CYCLES * 2; i++)
        CHECK(!bamm_handle_is_alive(old[i]));
    check_clean("scope_generations");
}

static void test_owning_storage(void) {
    bamm_handle owner = bamm_alloc_owner(16, 8);
    CHECK(!is_none(owner));
    bamm_arena_id storage = bamm_owner_storage(owner);
    CHECK(storage != BAMM_ARENA_NONE);
    bamm_using_open(owner);
    CHECK(bamm_current_arena() == storage);
    bamm_handle inner = bamm_alloc(8, 8);
    uint64_t v = 77;
    bamm_handle_write(inner, 0, &v, sizeof v);
    bamm_using_close();
    CHECK(bamm_current_arena() == bamm_main_arena());

    bamm_stats st;
    CHECK(bamm_leak_check(&st) == 1);
    CHECK(st.storage_arenas == 1);
    CHECK(st.orphan_storages == 0);

    bamm_arena_id dest = bamm_arena_open("ume-dest");
    bamm_handle owner2 = bamm_alloc_owner(8, 8);
    bamm_using_open(owner2);
    bamm_handle inner2 = bamm_alloc(8, 8);
    bamm_using_close();
    bamm_arena_close(dest);
    CHECK(!bamm_handle_is_alive(owner2));
    CHECK(!bamm_handle_is_alive(inner2));

    bamm_invalidate(owner);
    CHECK(!bamm_handle_is_alive(owner));
    CHECK(!bamm_handle_is_alive(inner));
    bamm_stats st2;
    bamm_stats_get(&st2);
    CHECK(st2.storage_arenas == 0);

    bamm_handle owner3 = bamm_alloc_owner(8, 8);
    bamm_using_open(owner3);
    CHECK(bamm_leak_check(NULL) == 0);
    bamm_using_close();
    CHECK(bamm_leak_check(NULL) == 1);
    bamm_invalidate(owner3);

    size_t page = (size_t)sysconf(_SC_PAGESIZE);
    bamm_stats storage_base;
    bamm_stats_get(&storage_base);
    bamm_handle grow_owner = bamm_alloc_owner(8, 8);
    bamm_arena_id grow_storage = bamm_owner_storage(grow_owner);
    bamm_stats storage_owned;
    bamm_stats_get(&storage_owned);
    CHECK(storage_owned.arena_bytes == storage_base.arena_bytes + page);

    bamm_handle fill = bamm_alloc_in(grow_storage, page - 16, 8);
    bamm_handle src = bamm_alloc_in(grow_storage, 16, 8);
    uint64_t fill_marker = UINT64_C(0x1111222233334444);
    uint64_t src_marker = UINT64_C(0x5555666677778888);
    bamm_handle_write(fill, 0, &fill_marker, sizeof fill_marker);
    bamm_handle_write(src, 0, &src_marker, sizeof src_marker);
    bamm_handle moved = bamm_transmute(src, grow_storage);
    CHECK(!bamm_handle_is_alive(src));
    CHECK(bamm_handle_is_alive(moved));
    CHECK(bamm_handle_is_alive(fill));
    uint64_t got = 0;
    bamm_handle_read(moved, 0, &got, sizeof got);
    CHECK(got == src_marker);
    got = 0;
    bamm_handle_read(fill, 0, &got, sizeof got);
    CHECK(got == fill_marker);
    bamm_stats storage_grown;
    bamm_stats_get(&storage_grown);
    CHECK(storage_grown.arena_bytes == storage_owned.arena_bytes + page);

    bamm_invalidate(moved);
    bamm_invalidate(fill);
    bamm_invalidate(grow_owner);
    bamm_stats storage_done;
    bamm_stats_get(&storage_done);
    CHECK(storage_done.arena_bytes == storage_base.arena_bytes);
    check_clean("owning_storage");
}

static void test_movement(void) {
    bamm_handle p = bamm_alloc(8, 8);
    uint64_t v = 42;
    bamm_handle_write(p, 0, &v, sizeof v);
    bamm_arena_id dest = bamm_arena_open("copy-dest");
    bamm_handle c = bamm_copy(p, dest);
    uint64_t cr = 0;
    bamm_handle_read(c, 0, &cr, sizeof cr);
    CHECK(cr == 42);
    uint64_t nv = 99;
    bamm_handle_write(c, 0, &nv, sizeof nv);
    bamm_handle_read(p, 0, &cr, sizeof cr);
    CHECK(cr == 42);
    bamm_handle m = bamm_transmute(p, dest);
    CHECK(!bamm_handle_is_alive(p));
    CHECK(bamm_handle_is_alive(m));
    bamm_handle_read(m, 0, &cr, sizeof cr);
    CHECK(cr == 42);
    bamm_invalidate(c);
    bamm_invalidate(m);
    bamm_arena_close(dest);

    bamm_handle s = bamm_alloc(8, 8);
    uint64_t sv = UINT64_C(0x68656c6c6f);
    bamm_handle_write(s, 0, &sv, sizeof sv);
    bamm_arena_id cdest = bamm_arena_open("clone-dest");
    bamm_handle sc = bamm_clone(s, cdest);
    CHECK(!same_handle(sc, s));
    CHECK(bamm_handle_is_alive(s));
    CHECK(bamm_handle_is_alive(sc));
    uint64_t cv = 0;
    bamm_handle_read(sc, 0, &cv, sizeof cv);
    CHECK(cv == sv);
    uint64_t changed = 99;
    bamm_handle_write(sc, 0, &changed, sizeof changed);
    bamm_handle_read(s, 0, &cv, sizeof cv);
    CHECK(cv == sv);
    bamm_invalidate(sc);
    CHECK(!bamm_handle_is_alive(sc));
    CHECK(bamm_handle_is_alive(s));
    bamm_arena_close(cdest);
    bamm_invalidate(s);

    bamm_arena_id src = bamm_arena_open("src-deep");
    bamm_handle s2 = bamm_alloc(8, 8);
    uint64_t deep_v = 0x64656570;
    bamm_handle_write(s2, 0, &deep_v, sizeof deep_v);
    bamm_handle moved = bamm_transmute_deep(s2, bamm_main_arena());
    CHECK(!bamm_handle_is_alive(s2));
    CHECK(bamm_handle_is_alive(moved));
    uint64_t moved_v = 0;
    bamm_handle_read(moved, 0, &moved_v, sizeof moved_v);
    CHECK(moved_v == deep_v);
    bamm_arena_close(src);
    bamm_handle_read(moved, 0, &moved_v, sizeof moved_v);
    CHECK(moved_v == deep_v);
    bamm_invalidate(moved);

    bamm_arena_id src2 = bamm_arena_open("src-shallow");
    bamm_handle owner = bamm_alloc_owner(8, 8);
    bamm_arena_id stored = bamm_owner_storage(owner);
    bamm_using_open(owner);
    bamm_handle inner = bamm_alloc(8, 8);
    uint64_t iv = 31337;
    bamm_handle_write(inner, 0, &iv, sizeof iv);
    bamm_using_close();
    bamm_handle moved_owner = bamm_transmute(owner, bamm_main_arena());
    CHECK(!bamm_handle_is_alive(owner));
    CHECK(bamm_handle_is_alive(moved_owner));
    CHECK(bamm_owner_storage(moved_owner) == stored);
    bamm_arena_close(src2);
    CHECK(bamm_handle_is_alive(inner));
    bamm_using_open(moved_owner);
    CHECK(bamm_current_arena() == stored);
    bamm_using_close();
    uint64_t ir = 0;
    bamm_handle_read(inner, 0, &ir, sizeof ir);
    CHECK(ir == iv);
    bamm_invalidate(moved_owner);
    CHECK(!bamm_handle_is_alive(inner));

    bamm_handle raw = bamm_alloc(8, 8);
    uint64_t rv = 5;
    bamm_handle_write(raw, 0, &rv, sizeof rv);
    bamm_handle deep_raw = bamm_transmute_deep(raw, bamm_main_arena());
    CHECK(!bamm_handle_is_alive(raw));
    bamm_handle_read(deep_raw, 0, &rv, sizeof rv);
    CHECK(rv == 5);
    bamm_invalidate(deep_raw);
    check_clean("movement");
}

static void test_transmute_graph(void) {
    bamm_arena_id dest = bamm_arena_open("dest");
    bamm_handle older = bamm_alloc(3, 1); // Must never be traced as links.
    bamm_arena_id src = bamm_arena_open("source");
    bamm_handle root = bamm_alloc(5 * sizeof(bamm_handle), 32);
    bamm_handle owner = bamm_alloc_owner(sizeof(bamm_handle), 8);
    bamm_arena_id storage = bamm_owner_storage(owner);
    bamm_handle held = bamm_alloc_in(storage, sizeof(bamm_handle), 8);
    bamm_handle child = bamm_alloc(sizeof(bamm_handle), 64);
    bamm_handle unrelated = bamm_alloc(7, 1);
    // Encounter owned storage before the owner. Its only link leads to a
    // cycle through a child, which must acquire a new destination entry.
    bamm_handle links[] = {held, owner, older, owner, BAMM_HANDLE_NONE};
    bamm_handle_write(root, 0, links, sizeof links);
    bamm_handle_write(held, 0, &child, sizeof child);
    bamm_handle_write(child, 0, &root, sizeof root);

    bamm_handle moved = bamm_transmute_graph(root, dest, trace_links);
    CHECK(!bamm_handle_is_alive(root) && !bamm_handle_is_alive(owner));
    CHECK(!bamm_handle_is_alive(child) && bamm_handle_is_alive(unrelated));
    CHECK(bamm_handle_is_alive(older) && bamm_handle_is_alive(held));
    CHECK(moved.entry != root.entry && moved.serial != root.serial);
    bamm_arena_close(src);
    bamm_handle_read(moved, 0, links, sizeof links);
    CHECK(same_handle(links[0], held) && same_handle(links[2], older));
    CHECK(same_handle(links[1], links[3]) && is_none(links[4]));
    CHECK(bamm_owner_storage(links[1]) == storage);
    bamm_handle new_child, back;
    bamm_handle_read(held, 0, &new_child, sizeof new_child);
    CHECK(new_child.entry != child.entry && bamm_handle_region(new_child) == dest);
    CHECK((uintptr_t)bamm_handle_at(new_child, 0, 0) % 64 == 0);
    bamm_handle_read(new_child, 0, &back, sizeof back);
    CHECK(same_handle(back, moved));
    CHECK(is_none(bamm_transmute_graph(BAMM_HANDLE_NONE, dest, trace_links)));

    // A subregion and its parent share an arena but have distinct scopes.
    bamm_subarena_open("sub");
    bamm_handle sub = bamm_alloc(sizeof(bamm_handle), 8);
    bamm_handle_write(sub, 0, &older, sizeof older);
    bamm_arena_id temporary = bamm_arena_open("temporary");
    bamm_handle out = bamm_transmute_graph(sub, temporary, trace_links);
    bamm_handle_read(out, 0, &back, sizeof back);
    CHECK(same_handle(back, older) && bamm_handle_is_alive(older));
    bamm_arena_close(temporary);
    bamm_subarena_close(dest);
    CHECK(bamm_handle_is_alive(older));
    bamm_arena_close(dest);
    check_clean("transmute_graph");
}

static void test_clone_map(void) {
    void *map = bamm_clone_map_new();
    CHECK(is_none(bamm_clone_map_get(map, BAMM_HANDLE_NONE)));
    bamm_handle old1 = bamm_alloc(8, 8);
    bamm_handle old2 = bamm_alloc(8, 8);
    bamm_handle new1 = bamm_alloc(8, 8);
    bamm_handle new2 = bamm_alloc(8, 8);
    CHECK(is_none(bamm_clone_map_get(map, old1)));
    bamm_clone_map_put(map, old1, new1);
    bamm_clone_map_put(map, old2, new2);
    bamm_clone_map_put(map, old1, new1);
    CHECK(same_handle(bamm_clone_map_get(map, old1), new1));
    CHECK(same_handle(bamm_clone_map_get(map, old2), new2));
    bamm_clone_map_free(map);
    bamm_invalidate(old1);
    bamm_invalidate(old2);
    bamm_invalidate(new1);
    bamm_invalidate(new2);

    bamm_handle root = bamm_alloc_owner(8, 8);
    bamm_using_open(root);
    bamm_handle nested = bamm_alloc(8, 8);
    bamm_using_close();
    bamm_handle target = bamm_alloc(8, 8);
    map = bamm_clone_map_new();
    bamm_clone_map_put(map, root, target);
    bamm_clone_map_put(map, nested, target);
    bamm_clone_map_invalidate_sources(map);
    CHECK(!bamm_handle_is_alive(root));
    CHECK(!bamm_handle_is_alive(nested));
    CHECK(bamm_handle_is_alive(target));
    bamm_invalidate(target);
}

static void test_slices_and_bytes(void) {
    bamm_handle arr = bamm_alloc(3 * sizeof(int32_t), 4);
    int32_t values[3] = {10, 20, 30};
    bamm_handle_write(arr, 0, values, sizeof values);
    bamm_slice all;
    bamm_slice_all(arr, sizeof(int32_t), &all);
    CHECK(bamm_slice_len(&all) == 3);
    int32_t *e0 = bamm_slice_at(&all, sizeof(int32_t), 0);
    int32_t *e2 = bamm_slice_at(&all, sizeof(int32_t), 2);
    CHECK(e0 && *e0 == 10);
    CHECK(e2 && *e2 == 30);
    bamm_slice mid;
    bamm_slice_sub(&all, 1, 3, &mid);
    CHECK(bamm_slice_len(&mid) == 2);
    int32_t *m0 = bamm_slice_at(&mid, sizeof(int32_t), 0);
    CHECK(m0 && *m0 == 20);
    *m0 = 21;
    int32_t r = 0;
    bamm_handle_read(arr, sizeof(int32_t), &r, sizeof r);
    CHECK(r == 21);

    bamm_handle arr2 = bamm_alloc(2 * sizeof(int32_t), 4);
    bamm_slice dst;
    bamm_slice_all(arr2, sizeof(int32_t), &dst);
    bamm_slice_copy(&dst, &mid, sizeof(int32_t));
    int32_t copied[2];
    bamm_handle_read(arr2, 0, copied, sizeof copied);
    CHECK(copied[0] == 21 && copied[1] == 30);

    bamm_invalidate(arr);
    CHECK(!bamm_handle_is_alive(all.storage));
    bamm_invalidate(arr2);

    bamm_handle zarr = bamm_alloc(0, 1);
    bamm_slice zs;
    bamm_slice_all(zarr, sizeof(int32_t), &zs);
    CHECK(bamm_slice_len(&zs) == 0);
    bamm_slice zb;
    bamm_slice_sub(&zs, 0, 0, &zb);
    CHECK(bamm_slice_len(&zb) == 0);
    bamm_invalidate(zarr);

    bamm_arena_id cstr_scope = bamm_arena_open("slice-cstr");
    bamm_handle word = bamm_alloc(3, 1);
    bamm_handle_write(word, 0, "abc", 3);
    bamm_slice ws;
    bamm_slice_all(word, 1, &ws);
    char *cstr = bamm_slice_cstr(&ws, cstr_scope);
    CHECK(strcmp(cstr, "abc") == 0);
    bamm_invalidate(word);
    bamm_arena_close(cstr_scope);

    bamm_arena_id a = bamm_arena_open("slice-scope");
    bamm_handle scoped = bamm_alloc(8, 4);
    bamm_slice sb;
    bamm_slice_all(scoped, sizeof(int32_t), &sb);
    bamm_arena_close(a);
    CHECK(!bamm_handle_is_alive(scoped));
    CHECK(!bamm_handle_is_alive(sb.storage));
    check_clean("slices_and_bytes");
}

static void test_slice_append(void) {
    bamm_arena_id a = bamm_arena_open("slice-append");
    bamm_handle arr = bamm_alloc_in(a, 5 * sizeof(int32_t), 4);
    int32_t init[5] = {1, 2, 3, 4, 5};
    bamm_handle_write(arr, 0, init, sizeof init);
    bamm_slice s;
    bamm_slice_all(arr, sizeof(int32_t), &s);

    int32_t next = 6;
    bamm_slice six;
    bamm_slice_append(&s, &next, sizeof next, 4, &six);
    CHECK(bamm_slice_len(&six) == 6);
    CHECK(!same_handle(six.storage, arr));
    for (int i = 0; i < 6; i++) {
        int32_t *v = bamm_slice_at(&six, sizeof(int32_t), (size_t)i);
        CHECK(v && *v == i + 1);
    }

    int32_t seven_val = 7;
    bamm_slice seven;
    bamm_slice_append(&six, &seven_val, sizeof seven_val, 4, &seven);
    CHECK(bamm_slice_len(&seven) == 7);
    CHECK(same_handle(seven.storage, six.storage));
    int32_t *last = bamm_slice_at(&seven, sizeof(int32_t), 6);
    CHECK(last && *last == 7);

    bamm_slice mid;
    bamm_slice_sub(&seven, 2, 4, &mid);
    int32_t extra = 99;
    bamm_slice moved;
    bamm_slice_append(&mid, &extra, sizeof extra, 4, &moved);
    CHECK(bamm_slice_len(&moved) == 3);
    CHECK(!same_handle(moved.storage, seven.storage));
    CHECK(moved.offset == 0);
    CHECK(*(int32_t *)bamm_slice_at(&moved, sizeof(int32_t), 0) == 3);
    CHECK(*(int32_t *)bamm_slice_at(&moved, sizeof(int32_t), 1) == 4);
    CHECK(*(int32_t *)bamm_slice_at(&moved, sizeof(int32_t), 2) == 99);
    CHECK(bamm_slice_len(&seven) == 7);
    CHECK(*(int32_t *)bamm_slice_at(&seven, sizeof(int32_t), 2) == 3);

    bamm_handle empty = bamm_alloc_in(a, 0, 4);
    bamm_slice es;
    bamm_slice_all(empty, sizeof(int32_t), &es);
    int32_t one = 11;
    bamm_slice first;
    bamm_slice_append(&es, &one, sizeof one, 4, &first);
    CHECK(bamm_slice_len(&first) == 1);
    CHECK(*(int32_t *)bamm_slice_at(&first, sizeof(int32_t), 0) == 11);

    bamm_arena_close(a);
    CHECK(!bamm_handle_is_alive(first.storage));
    CHECK(!bamm_handle_is_alive(seven.storage));
    check_clean("slice_append");
}

static void test_escape_slice_storage(void) {
    bamm_handle before = bamm_alloc(8, 8);
    bamm_arena_id sub = bamm_subarena_open("slice-storage");
    CHECK(sub == bamm_current_arena());
    bamm_handle storage = bamm_alloc(5, 1);
    bamm_handle_write(storage, 0, "Alpha", 5);
    bamm_slice slice;
    bamm_slice_all(storage, 1, &slice);
    bamm_handle throwaway = bamm_alloc(4, 1);
    bamm_handle moved = bamm_escape(storage);
    CHECK(same_handle(storage, moved));
    CHECK(!bamm_handle_is_alive(throwaway));
    CHECK(bamm_handle_is_alive(moved));
    CHECK(bamm_current_arena() == bamm_main_arena());
    slice.storage = moved;
    CHECK(bamm_slice_len(&slice) == 5);
    const char *p = bamm_slice_at(&slice, 1, 0);
    CHECK(p != NULL && memcmp(p, "Alpha", 5) == 0);
    bamm_invalidate(moved);
    bamm_invalidate(before);
    check_clean("escape_slice_storage");
}

static void test_table_find(void) {
    bamm_arena_id a = bamm_arena_open("table-find");
    bamm_handle ints = bamm_alloc_in(a, 2 * sizeof(int32_t), 4);
    int32_t init[2] = {10, 20};
    bamm_handle_write(ints, 0, init, sizeof init);
    bamm_slice keys;
    bamm_slice_all(ints, sizeof(int32_t), &keys);
    int32_t needle = 20;
    CHECK(bamm_table_find(&keys, sizeof(int32_t), 0, &needle) == 1);
    needle = 30;
    CHECK(bamm_table_find(&keys, sizeof(int32_t), 0, &needle) == 2);

    bamm_handle words = bamm_alloc_in(a, 3, 1);
    bamm_handle_write(words, 0, "abc", 3);
    bamm_handle words2 = bamm_alloc_in(a, 3, 1);
    bamm_handle_write(words2, 0, "abd", 3);
    bamm_handle empty_word = bamm_alloc_in(a, 0, 1);
    bamm_slice sk[2];
    bamm_slice_all(words, 1, &sk[0]);
    bamm_slice_all(words2, 1, &sk[1]);
    bamm_handle skey_store = bamm_alloc_in(a, 2 * sizeof(bamm_slice), 8);
    bamm_handle_write(skey_store, 0, sk, sizeof sk);
    bamm_slice skeys;
    bamm_slice_all(skey_store, sizeof(bamm_slice), &skeys);
    bamm_slice find_slice = sk[1];
    CHECK(bamm_table_find(&skeys, sizeof(bamm_slice), 1, &find_slice) == 1);
    bamm_slice empty_slice;
    bamm_slice_all(empty_word, 1, &empty_slice);
    CHECK(bamm_table_find(&skeys, sizeof(bamm_slice), 1, &empty_slice) == 2);
    bamm_handle other = bamm_alloc_in(a, 3, 1);
    bamm_handle_write(other, 0, "zzz", 3);
    bamm_slice zslice;
    bamm_slice_all(other, 1, &zslice);
    CHECK(bamm_table_find(&skeys, sizeof(bamm_slice), 1, &zslice) == 2);

    bamm_arena_close(a);
    check_clean("table_find");
}

static void test_local_handles(void) {
    int32_t buf[4] = {1, 2, 3, 4};
    test_entry_buf entry;
    bamm_handle h = test_local_handle(&entry, buf, sizeof buf, 4,
                                      TEST_KIND_STACK);
    bamm_stats before;
    bamm_stats_get(&before);
    CHECK(before.live_handles == 0);
    CHECK(!is_none(h));
    CHECK(bamm_handle_is_alive(h));
    CHECK(bamm_handle_size(h) == sizeof buf);
    CHECK(bamm_handle_region(h) == BAMM_ARENA_NONE);
    int32_t got = 0;
    bamm_handle_read(h, 2 * sizeof(int32_t), &got, sizeof got);
    CHECK(got == 3);
    int32_t next = 42;
    bamm_handle_write(h, sizeof(int32_t), &next, sizeof next);
    CHECK(buf[1] == 42);
    CHECK(bamm_handle_at(h, 0, sizeof buf) == buf);

    bamm_slice s;
    bamm_slice_all(h, sizeof(int32_t), &s);
    CHECK(bamm_slice_len(&s) == 4);
    int32_t *e0 = bamm_slice_at(&s, sizeof(int32_t), 0);
    CHECK(e0 && *e0 == 1);
    *e0 = 7;
    CHECK(buf[0] == 7);

    bamm_stats during;
    bamm_stats_get(&during);
    CHECK(during.live_handles == 0);
    CHECK(during.live_bytes == 0);

    bamm_arena_id a = bamm_arena_open("local-copy");
    bamm_handle c = bamm_copy(h, a);
    CHECK(bamm_handle_region(c) == a);
    int32_t cv = 0;
    bamm_handle_read(c, 0, &cv, sizeof cv);
    CHECK(cv == 7);
    bamm_handle cl = bamm_clone(h, a);
    cv = 0;
    bamm_handle_read(cl, 0, &cv, sizeof cv);
    CHECK(cv == 7);
    bamm_invalidate(c);
    bamm_invalidate(cl);
    bamm_arena_close(a);

    bamm_owner_ensure_storage(h);
    bamm_arena_id st = bamm_owner_storage(h);
    CHECK(st != BAMM_ARENA_NONE);
    CHECK(bamm_handle_region(h) == st);
    bamm_invalidate(h);
    CHECK(!bamm_handle_is_alive(h));
    bamm_stats after;
    bamm_stats_get(&after);
    CHECK(after.storage_arenas == 0);

    int32_t buf2[4] = {7, 2, 3, 4};
    test_entry_buf entry2;
    bamm_handle h2 = test_local_handle(&entry2, buf2, sizeof buf2, 4,
                                       TEST_KIND_STACK);
    bamm_arena_id ta = bamm_arena_open("local-transmute");
    bamm_handle moved = bamm_transmute(h2, ta);
    CHECK(!bamm_handle_is_alive(h2));
    CHECK(bamm_handle_is_alive(moved));
    CHECK(bamm_handle_region(moved) == ta);
    int32_t tv = 0;
    bamm_handle_read(moved, 0, &tv, sizeof tv);
    CHECK(tv == 7);
    bamm_arena_close(ta);
    CHECK(!bamm_handle_is_alive(moved));

    int32_t sbuf[2] = {9, 10};
    test_entry_buf sentry;
    bamm_handle stat = test_local_handle(&sentry, sbuf, sizeof sbuf, 4,
                                         TEST_KIND_STATIC);
    CHECK(bamm_handle_is_alive(stat));
    CHECK(bamm_handle_region(stat) == BAMM_ARENA_NONE);
    bamm_handle sc = bamm_copy(stat, bamm_main_arena());
    CHECK(bamm_handle_is_alive(sc));
    bamm_invalidate(sc);
    check_clean("local_handles");
}

static void test_frame_storage(void) {
    _Alignas(8) uint8_t slots[3][96];
    void *scope = NULL;
    bamm_handle first = bamm_local_init(slots[0], 8, 8, 0, &scope, 1);
    bamm_handle second = bamm_local_init(slots[1], 8, 8, 0, &scope, 1);
    bamm_handle third = bamm_local_init(slots[2], 8, 8, 0, &scope, 1);
    CHECK(bamm_handle_at(first, 0, 8) == slots[0] + 88);
    check_clean("local entries do not allocate");
    bamm_owner_ensure_storage(first);
    bamm_owner_ensure_storage(second);
    bamm_owner_ensure_storage(third);
    bamm_handle child = bamm_alloc_in(bamm_owner_storage(first), 8, 8);
    bamm_invalidate(second);
    bamm_handle moved = bamm_transmute(third, bamm_main_arena());
    bamm_scope_end(&scope);
    CHECK(scope == NULL);
    CHECK(!bamm_handle_is_alive(child));
    CHECK(!bamm_handle_is_alive(first));
    CHECK(bamm_owner_storage(moved) != 0);
    bamm_invalidate(moved);
    bamm_handle reused = bamm_local_init(slots[0], 3, 1, 0, &scope, 0);
    CHECK(!bamm_handle_is_alive(first));
    CHECK(bamm_handle_size(reused) == 3);
    check_clean("local owner cleanup");
}

static void test_leak_tools(void) {
    bamm_stats st;
    CHECK(bamm_leak_check(&st) == 1);
    CHECK(st.open_contexts == 0);
    CHECK(st.orphan_storages == 0);

    bamm_arena_id a = bamm_arena_open("leak-check");
    bamm_stats_get(&st);
    CHECK(st.open_contexts == 1);
    CHECK(st.live_arenas == 2);
    CHECK(bamm_leak_check(&st) == 0);
    bamm_arena_close(a);
    CHECK(bamm_leak_check(&st) == 1);

    bamm_arena_id sub = bamm_subarena_open("leak-sub");
    CHECK(bamm_leak_check(NULL) == 0);
    bamm_subarena_close(sub);
    CHECK(bamm_leak_check(NULL) == 1);

    bamm_handle owner = bamm_alloc_owner(8, 8);
    bamm_using_open(owner);
    CHECK(bamm_leak_check(NULL) == 0);
    bamm_using_close();
    CHECK(bamm_leak_check(NULL) == 1);
    bamm_invalidate(owner);
    check_clean("leak_tools");
}


static void trap_format_dead_slice(void) {
    bamm_handle storage = bamm_alloc(3, 1);
    bamm_handle_write(storage, 0, "abc", 3);
    bamm_slice sl;
    bamm_slice_all(storage, 1, &sl);
    bamm_invalidate(storage);
    bamm_piece pieces[1];
    memset(pieces, 0, sizeof pieces);
    pieces[0].kind = BAMM_PIECE_SLICE;
    pieces[0].storage = sl.storage;
    pieces[0].a = sl.offset;
    pieces[0].b = sl.len;
    bamm_slice out;
    bamm_format(bamm_main_arena(), pieces, 1, &out);
}

static void test_builtin_format(void) {
    bamm_arena_id a = bamm_arena_open("builtin-format");
    bamm_handle storage = bamm_alloc_in(a, 2, 1);
    bamm_handle_write(storage, 0, "hi", 2);
    bamm_slice sl;
    bamm_slice_all(storage, 1, &sl);
    float f = 1.5f;
    double d = 2.25;
    bamm_piece pieces[8];
    memset(pieces, 0, sizeof pieces);
    pieces[0].kind = BAMM_PIECE_STATIC;
    pieces[0].a = (uint64_t)(uintptr_t)"a";
    pieces[0].b = 1;
    pieces[1].kind = BAMM_PIECE_SIGNED;
    pieces[1].a = (uint64_t)(int64_t)-7;
    pieces[1].b = 0;
    pieces[2].kind = BAMM_PIECE_UNSIGNED;
    pieces[2].a = UINT64_C(18446744073709551615);
    pieces[2].b = 0;
    pieces[3].kind = BAMM_PIECE_SLICE;
    pieces[3].storage = sl.storage;
    pieces[3].a = (uint64_t)sl.offset;
    pieces[3].b = (uint64_t)sl.len;
    pieces[4].kind = BAMM_PIECE_F32;
    pieces[4].a = (uint64_t)(uintptr_t)&f;
    pieces[4].b = 0;
    pieces[5].kind = BAMM_PIECE_F64;
    pieces[5].a = (uint64_t)(uintptr_t)&d;
    pieces[5].b = 0;
    pieces[6].kind = BAMM_PIECE_BOOL;
    pieces[6].a = 1;
    pieces[6].b = 0;
    pieces[7].kind = BAMM_PIECE_BOOL;
    pieces[7].a = 0;
    pieces[7].b = 0;
    bamm_slice out;
    bamm_format(a, pieces, 8, &out);
    const char *expected =
        "a-718446744073709551615hi1.52.25truefalse";
    CHECK(out.len == strlen(expected));
    const char *text = bamm_slice_at(&out, 1, 0);
    CHECK(text != NULL && memcmp(text, expected, out.len) == 0);

    bamm_slice empty;
    bamm_format(a, NULL, 0, &empty);
    CHECK(empty.len == 0);
    CHECK(empty.offset == 0);
    CHECK(!is_none(empty.storage));
    CHECK(bamm_handle_is_alive(empty.storage));
    CHECK(bamm_handle_size(empty.storage) == 0);

    bamm_arena_close(a);
    CHECK(!bamm_handle_is_alive(out.storage));
    CHECK(!bamm_handle_is_alive(empty.storage));
    CHECK(!bamm_handle_is_alive(storage));
    check_clean("builtin_format");
}

static void test_builtin_write_stdout(void) {
    bamm_handle storage = bamm_alloc(2, 1);
    bamm_handle_write(storage, 0, "hi", 2);
    bamm_slice sl;
    bamm_slice_all(storage, 1, &sl);
    fflush(NULL);
    int fds[2];
    CHECK(pipe(fds) == 0);
    pid_t pid = fork();
    if (pid == 0) {
        close(fds[0]);
        dup2(fds[1], STDOUT_FILENO);
        close(fds[1]);
        bamm_write_stdout(&sl, 1);
        _exit(0);
    }
    close(fds[1]);
    char buf[16];
    memset(buf, 0, sizeof buf);
    size_t total = 0;
    for (;;) {
        ssize_t n = read(fds[0], buf + total, sizeof(buf) - 1 - total);
        if (n <= 0) break;
        total += (size_t)n;
        if (total >= sizeof(buf) - 1) break;
    }
    close(fds[0]);
    int status = 0;
    CHECK(waitpid(pid, &status, 0) == pid);
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 0);
    CHECK(total == 3 && memcmp(buf, "hi\n", 3) == 0);
    bamm_invalidate(storage);
    check_clean("builtin_write_stdout");
}

static void test_poison_disabled(void) {
    uint8_t bytes[8];
    for (size_t i = 0; i < sizeof bytes; ++i) bytes[i] = (uint8_t)(i + 1);
    bamm_poison(bytes, sizeof bytes);
    for (size_t i = 0; i < sizeof bytes; ++i)
        CHECK(bytes[i] == (uint8_t)(i + 1));
}

static void test_poison_enabled(void) {
    uint8_t bytes[16];
    memset(bytes, 0x11, sizeof bytes);
    bamm_poison(bytes, sizeof bytes);
    for (size_t i = 0; i < sizeof bytes; ++i) CHECK(bytes[i] == 0xA5);

    bamm_arena_id a = bamm_arena_open("poison");
    bamm_handle kept = bamm_alloc(8, 8);
    uint8_t *kept_bytes = bamm_handle_at(kept, 0, 8);
    memset(kept_bytes, 0x11, 8);
    bamm_subarena_open("poison-sub");
    bamm_handle dead = bamm_alloc(64, 8);
    uint8_t *dead_bytes = bamm_handle_at(dead, 0, 64);
    memset(dead_bytes, 0x22, 64);
    bamm_subarena_close(a);
    CHECK(dead_bytes[0] == 0xA5 && dead_bytes[63] == 0xA5);
    CHECK(kept_bytes[0] == 0x11 && kept_bytes[7] == 0x11);
    bamm_arena_close(a);
    check_clean("poison_enabled");
}

int main(int argc, char **argv) {
    unsetenv("MONK_POISON");
    bamm_init(argc, argv);
    test_poison_disabled();
    bamm_arena_id probe = bamm_arena_open("before-restart");
    bamm_handle first = bamm_alloc(1, 1);
    test_entry before, after;
    memcpy(&before, first.entry, sizeof before);
    bamm_arena_close(probe);
    CHECK(bamm_shutdown() == 1);
    setenv("MONK_POISON", "1", 1);
    bamm_init(argc, argv);
    probe = bamm_arena_open("after-restart");
    bamm_handle second = bamm_alloc(1, 1);
    memcpy(&after, second.entry, sizeof after);
    CHECK(after.scope_gen > before.scope_gen);
    CHECK(second.serial > first.serial);
    bamm_arena_close(probe);
    CHECK(bamm_argc == argc);
    CHECK(bamm_argv == argv);
    CHECK(bamm_get_argc() == argc);
    CHECK(bamm_get_argv(0) == argv[0]);
    CHECK(bamm_get_argv(-1) == NULL);
    CHECK(bamm_get_argv(argc) == NULL);
    test_poison_enabled();
    bamm_stats baseline;
    bamm_stats_get(&baseline);
    CHECK(baseline.live_arenas == 1);
    CHECK(baseline.live_handles == 0);

    test_reserve_commit();
    test_handles();
    test_entry_chunks();
    test_arena_entries();
    test_escape_retract();
    test_deep_escape();
    test_escape_overlap();
    test_deep_escape_worklist();
    test_growth();
    test_subarena_inline();
    test_arena_scopes();
    test_subarena_and_escape();
    test_destination_scope();
    test_storage_birth_scope();
    test_scope_generations();
    test_checkpoint_close();
    test_flat_escape_overlap();
    test_owning_storage();
    test_movement();
    test_transmute_graph();
    test_clone_map();
    test_slices_and_bytes();
    test_slice_append();
    test_table_find();
    test_escape_slice_storage();
    test_local_handles();
    test_frame_storage();
    test_leak_tools();
    test_builtin_format();
    test_builtin_write_stdout();

    expect_trap(trap_closed_storage_id, "closed storage id");
    expect_trap(trap_dead_handle, "dead handle");
    expect_trap(trap_stale_serial, "stale serial");
    expect_trap(trap_bounds, "bounds");
    expect_trap(trap_copy_owning, "copy owning");
    expect_trap(trap_clone_owning, "clone owning");
    expect_trap(trap_deep_owning, "deep owning");
    expect_trap(trap_escape_outside, "escape outside subarena");
    expect_trap(trap_slice_bounds, "slice bounds");
    expect_trap(trap_local_append, "local append");
    expect_trap(trap_local_escape, "local escape");
    expect_trap(trap_format_dead_slice, "format dead slice");

    check_clean("before shutdown");
    int32_t live_local_buf[2] = {5, 6};
    test_entry_buf live_local_entry;
    bamm_handle live_local = test_local_handle(
        &live_local_entry, live_local_buf, sizeof live_local_buf, 4,
        TEST_KIND_STACK);
    CHECK(bamm_handle_is_alive(live_local));
    bamm_stats pre_shutdown;
    bamm_stats_get(&pre_shutdown);
    CHECK(pre_shutdown.live_handles == 0);
    int clean = bamm_shutdown();
    CHECK(clean == 1);

    if (failures != 0) {
        fprintf(stderr, "%d test(s) failed\n", failures);
        return 1;
    }
    printf("bamm tests: ok\n");
    return 0;
}
