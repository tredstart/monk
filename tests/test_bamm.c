#define _GNU_SOURCE
#include "bamm.h"

#include <fcntl.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

static int failures = 0;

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

static void trap_copy_owning(void) {
    bamm_handle s = bamm_string_new("x", 1);
    (void)bamm_copy(s, bamm_main_arena());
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

static void test_handles(void) {
    CHECK(!bamm_handle_is_alive(BAMM_HANDLE_NONE));
    bamm_handle h = bamm_alloc(16, 8);
    CHECK(h != BAMM_HANDLE_NONE);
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
    CHECK(z != BAMM_HANDLE_NONE);
    CHECK(bamm_handle_is_alive(z));
    CHECK(bamm_handle_size(z) == 0);
    CHECK(bamm_handle_at(z, 0, 0) != NULL);
    bamm_invalidate(z);
    check_clean("handles");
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
    CHECK(!bamm_handle_is_alive(escaping));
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
    bamm_handle s = bamm_string_new("escaped", 7);
    bamm_slice original;
    bamm_string_bytes(s, &original);
    bamm_handle escaped = bamm_escape(s);
    CHECK(!bamm_handle_is_alive(s));
    CHECK(bamm_handle_is_alive(escaped));
    CHECK(!bamm_handle_is_alive(killed));
    CHECK(bamm_handle_is_alive(original.storage));
    CHECK(bamm_current_arena() == bamm_main_arena());
    CHECK(bamm_string_len(escaped) == 7);
    bamm_slice bytes;
    bamm_string_bytes(escaped, &bytes);
    CHECK(bytes.len == 7);
    CHECK(memcmp(bamm_slice_at(&bytes, 1, 0), "escaped", 7) == 0);

    bamm_invalidate(escaped);
    CHECK(!bamm_handle_is_alive(escaped));
    CHECK(!bamm_handle_is_alive(original.storage));

    bamm_handle raw = bamm_alloc(8, 8);
    bamm_handle raw_outer = bamm_alloc(8, 8);
    (void)raw_outer;
    bamm_arena_id sub2 = bamm_subarena_open("raw-escape");
    uint64_t rv = 456;
    bamm_handle src = bamm_alloc(8, 8);
    bamm_handle_write(src, 0, &rv, sizeof rv);
    bamm_handle moved = bamm_escape(src);
    CHECK(!bamm_handle_is_alive(src));
    CHECK(bamm_current_arena() == bamm_main_arena());
    uint64_t got = 0;
    bamm_handle_read(moved, 0, &got, sizeof got);
    CHECK(got == rv);
    (void)raw;
    (void)sub2;

    bamm_arena_id sub3 = bamm_subarena_open("scratch2");
    bamm_handle t = bamm_string_new("gone", 4);
    bamm_slice tb;
    bamm_string_bytes(t, &tb);
    bamm_subarena_close(sub3);
    CHECK(!bamm_handle_is_alive(t));
    CHECK(!bamm_handle_is_alive(tb.storage));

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
    CHECK(!bamm_handle_is_alive(owner_in_sub));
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

static void test_owning_storage(void) {
    bamm_handle owner = bamm_alloc_owner(16, 8);
    CHECK(owner != BAMM_HANDLE_NONE);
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

    bamm_handle s = bamm_string_new("hello", 5);
    bamm_arena_id cdest = bamm_arena_open("clone-dest");
    bamm_handle sc = bamm_clone(s, cdest);
    CHECK(sc != s);
    CHECK(bamm_handle_is_alive(s));
    CHECK(bamm_handle_is_alive(sc));
    bamm_slice ss, cs;
    bamm_string_bytes(s, &ss);
    bamm_string_bytes(sc, &cs);
    CHECK(ss.storage != cs.storage);
    CHECK(memcmp(bamm_slice_at(&ss, 1, 0), "hello", 5) == 0);
    CHECK(memcmp(bamm_slice_at(&cs, 1, 0), "hello", 5) == 0);
    memcpy(bamm_slice_at(&ss, 1, 0), "j", 1);
    CHECK(memcmp(bamm_slice_at(&cs, 1, 0), "hello", 5) == 0);
    bamm_invalidate(sc);
    CHECK(!bamm_handle_is_alive(sc));
    CHECK(!bamm_handle_is_alive(cs.storage));
    CHECK(bamm_handle_is_alive(s));
    CHECK(memcmp(bamm_slice_at(&ss, 1, 0), "jello", 5) == 0);
    bamm_arena_close(cdest);
    bamm_invalidate(s);

    bamm_arena_id src = bamm_arena_open("src-deep");
    bamm_handle s2 = bamm_string_new("deep", 4);
    bamm_slice ss2;
    bamm_string_bytes(s2, &ss2);
    bamm_arena_id old_storage = bamm_owner_storage(s2);
    bamm_handle moved = bamm_transmute_deep(s2, bamm_main_arena());
    CHECK(!bamm_handle_is_alive(s2));
    CHECK(!bamm_handle_is_alive(ss2.storage));
    CHECK(bamm_handle_is_alive(moved));
    CHECK(bamm_owner_storage(moved) != old_storage);
    bamm_slice mb;
    bamm_string_bytes(moved, &mb);
    CHECK(memcmp(bamm_slice_at(&mb, 1, 0), "deep", 4) == 0);
    bamm_arena_close(src);
    CHECK(memcmp(bamm_slice_at(&mb, 1, 0), "deep", 4) == 0);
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

static void test_slices_and_strings(void) {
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
    bamm_invalidate(zarr);

    bamm_handle empty = bamm_string_new(NULL, 0);
    CHECK(bamm_string_len(empty) == 0);
    bamm_slice eb;
    bamm_string_bytes(empty, &eb);
    CHECK(bamm_slice_len(&eb) == 0);
    bamm_invalidate(empty);
    CHECK(!bamm_handle_is_alive(eb.storage));

    bamm_arena_id a = bamm_arena_open("string-scope");
    bamm_handle scoped = bamm_string_new("scope", 5);
    bamm_slice sb;
    bamm_string_bytes(scoped, &sb);
    bamm_arena_close(a);
    CHECK(!bamm_handle_is_alive(scoped));
    CHECK(!bamm_handle_is_alive(sb.storage));
    check_clean("slices_and_strings");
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

int main(int argc, char **argv) {
    bamm_init(argc, argv);
    CHECK(bamm_argc == argc);
    CHECK(bamm_argv == argv);
    bamm_stats baseline;
    bamm_stats_get(&baseline);
    CHECK(baseline.live_arenas == 1);
    CHECK(baseline.live_handles == 0);

    test_handles();
    test_escape_retract();
    test_arena_scopes();
    test_subarena_and_escape();
    test_owning_storage();
    test_movement();
    test_slices_and_strings();
    test_leak_tools();

    expect_trap(trap_dead_handle, "dead handle");
    expect_trap(trap_bounds, "bounds");
    expect_trap(trap_copy_owning, "copy owning");
    expect_trap(trap_escape_outside, "escape outside subarena");
    expect_trap(trap_slice_bounds, "slice bounds");

    check_clean("before shutdown");
    int clean = bamm_shutdown();
    CHECK(clean == 1);

    if (failures != 0) {
        fprintf(stderr, "%d test(s) failed\n", failures);
        return 1;
    }
    printf("bamm tests: ok\n");
    return 0;
}
