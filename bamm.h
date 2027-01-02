#ifndef BAMM_H
#define BAMM_H

#include <stddef.h>
#include <stdint.h>

// Bolt Action Memory Model runtime, QBE-facing API.
// Scalar and pointer values cross the ABI directly. Handles are two-word
// aggregates `{ entry, serial }` matched by QBE's `:bamm_handle` type.
// Arena ids are opaque 64-bit scalars; zero is never valid.

typedef struct bamm_handle_entry bamm_handle_entry;

typedef struct bamm_handle {
    bamm_handle_entry *entry;
    uint64_t serial;
} bamm_handle;

typedef uint64_t bamm_arena_id;

#define BAMM_HANDLE_NONE ((bamm_handle){ NULL, 0 })
#define BAMM_ARENA_NONE ((bamm_arena_id)0)

// Non-owning slice: backing allocation handle, offset, length.
// Representation is internal; source uses (len s), s[i], and s[a:b].
typedef struct bamm_slice {
    bamm_handle storage;
    size_t offset;
    size_t len;
} bamm_slice;

// --- lifecycle, accounting, leak verification ------------------------------

extern int bamm_argc;
extern char **bamm_argv;

void bamm_init(int argc, char **argv);

// MONK_POISON=1 fills dead stack slots and destroyed arena storage with 0xA5.
// Generated code calls this when a local scope ends; it is a no-op otherwise.
void bamm_poison(void *ptr, size_t size);

// Process arguments captured by bamm_init. Exposed through accessors because
// Monk FFI binds functions, not foreign global variables.
int bamm_get_argc(void);
const char *bamm_get_argv(int index);

// Returns 1 when no unclosed arena/subarena/using context, leaked named arena,
// or orphaned owning storage was found before cleanup; 0 otherwise.
// Shutdown still releases everything, then verifies all internal maps are gone.
int bamm_shutdown(void);

typedef struct bamm_stats {
    size_t live_arenas;      // all live arenas, including main and storage
    size_t live_handles;     // live handle slots
    size_t live_bytes;       // live handle payload bytes
    size_t arena_bytes;      // reserved virtual bytes held by live arenas
    size_t committed_bytes;  // committed writable arena bytes
    size_t internal_bytes;   // mapped bytes held by runtime bookkeeping
    size_t open_contexts;    // open arena/subarena/using scopes
    size_t storage_arenas;   // live owner-tied storage arenas
    size_t orphan_storages;  // storage arenas with no owning handle
} bamm_stats;

void bamm_stats_get(bamm_stats *out);

// 1 = clean, 0 = leak. Fills out when non-null.
// Live handles and their storage in main are not leaks: main releases them
// wholesale at shutdown. Open scopes and named/storage arenas are.
int bamm_leak_check(bamm_stats *out);

// --- arenas, subarenas, using ----------------------------------------------

bamm_arena_id bamm_main_arena(void);
bamm_arena_id bamm_current_arena(void);

// Named full arena: opens a lexical scope and selects it as allocation target.
bamm_arena_id bamm_arena_open(const char *name);
void bamm_arena_close(bamm_arena_id id);

// Named subarena: retractable checkpoint in the current target arena.
// Open returns the containing arena id. Close resets the entry and bump
// watermarks in constant time. Handles in discarded storage become invalid
// immediately. Allocation, statistics and shutdown reclaim that storage.
bamm_arena_id bamm_subarena_open(const char *name);
// A named using block may select a different target from the context stack.
bamm_arena_id bamm_subarena_open_in(bamm_arena_id dest, const char *name);
void bamm_subarena_close(bamm_arena_id id);

// Close the current checkpoint while retaining the same handle. A flat
// escape preserves one allocation. Deep escape traces its reachable graph.
bamm_handle bamm_escape(bamm_handle value);
typedef void (*bamm_trace_fn)(void *ctx, const void *bytes, size_t size);
bamm_handle bamm_escape_deep(bamm_handle value, bamm_trace_fn trace);
// Generated trace functions pass the address of a handle or slice descriptor.
void bamm_trace_child(void *ctx, const void *slot, bamm_trace_fn trace);

// Ensures an owning or stack/static owning header has an attached storage
// arena.
void bamm_owner_ensure_storage(bamm_handle owner);

// Selects an owning value's storage arena for subsequent allocations.
void bamm_using_open(bamm_handle owner);
void bamm_using_close(void);

// Storage arena tied to an owning header, or BAMM_ARENA_NONE.
bamm_arena_id bamm_owner_storage(bamm_handle owner);

// --- handles and bounds-checked access -------------------------------------

// Generated code provides an 8-aligned slot of 88 + size bytes for a
// local entry and payload. A nonzero destination places fresh data directly
// in the destination arena. Static slots use a null scope.
bamm_handle bamm_local_init(void *slot, size_t size, size_t align,
                            bamm_arena_id dest, void *scope, int owning);
void bamm_scope_end(void *scope);

// Allocate a plain header in the current target.
bamm_handle bamm_alloc(size_t size, size_t align);

// Allocate an owning header in the current target plus tied storage arena.
bamm_handle bamm_alloc_owner(size_t size, size_t align);

// Explicit destinations used by movement lowering and generated clone code.
bamm_handle bamm_alloc_in(bamm_arena_id dest, size_t size, size_t align);
bamm_handle bamm_alloc_array_in(bamm_arena_id dest, size_t count,
                                size_t elem_size, size_t align);
bamm_handle bamm_alloc_owner_in(bamm_arena_id dest, size_t size, size_t align);

int bamm_handle_is_alive(bamm_handle h);
size_t bamm_handle_size(bamm_handle h);

// Arena owning or holding the value: attached owner storage first, then the
// entry's region. Stack/static handles without storage return 0.
bamm_arena_id bamm_handle_region(bamm_handle h);

// Bounds-checked access. Panics on dead handles or out-of-range access.
// Returned pointers are transient: reload after calls that may grow/compact.
void *bamm_handle_at(bamm_handle h, size_t offset, size_t len);
void bamm_handle_read(bamm_handle h, size_t offset, void *out, size_t len);
void bamm_handle_write(bamm_handle h, size_t offset, const void *in, size_t len);

// --- movement forms ---------------------------------------------------------

// copy: flat shallow copy, non-owning only. Panics on owning values and
// suggests clone in the diagnostic.
bamm_handle bamm_copy(bamm_handle src, bamm_arena_id dest);

// clone: deep copy. Runtime handles plain values; user owning types are
// lowered by the compiler with alloc_owner_in and field-wise calls, because
// only the compiler knows their layout.
bamm_handle bamm_clone(bamm_handle src, bamm_arena_id dest);

// transmute: shallow header move into dest; source handle dies. An owning
// header's tied storage travels with the header; embedded handle fields stay
// pointing at their original storage.
bamm_handle bamm_transmute(bamm_handle src, bamm_arena_id dest);

// Deep moves use the compiler's type trace. The two-argument entry point
// is for plain allocations without embedded handles.
bamm_handle bamm_transmute_graph(bamm_handle root, bamm_arena_id dest, bamm_trace_fn trace);
bamm_handle bamm_transmute_deep(bamm_handle src, bamm_arena_id dest);

// Clone traversal map: old handle -> new handle. Generated clone helpers use
// it to break cycles and preserve sharing. Deep moves also use it to
// rewrite references after allocating new entries. The invalidate_sources
// form invalidates all old entries and is only safe on exclusively held maps.
void *bamm_clone_map_new(void);
// Return zero for a cycle, with out set to the view already being cloned.
int bamm_clone_view_enter(void *map, void *slot, const bamm_slice *src, bamm_slice *out);
void bamm_clone_view_leave(void *map);
bamm_handle bamm_clone_map_get(const void *map, bamm_handle old_handle);
void bamm_clone_map_put(void *map, bamm_handle old_handle, bamm_handle new_handle);
void bamm_clone_map_free(void *map);
void bamm_clone_map_invalidate_sources(void *map);

// invalidate: ends a value's life and marks its memory free to compact.
// It is not drop and does not free the arena. It is not shallow: storage
// held through the handle is invalidated/dead with it, including nested
// owning handles destroyed when the storage arena is torn down.
// In this runtime compaction is not implemented; holes are reclaimed when
// the containing arena closes.
void bamm_invalidate(bamm_handle h);

// --- non-owning slices ------------------------------------------------------

// Covers the whole backing allocation (length = size / elem_size).
void bamm_slice_all(bamm_handle storage, size_t elem_size, bamm_slice *out);
// Copy a byte slice into `dest` with a trailing NUL and return the pointer.
void *bamm_slice_cstr(const bamm_slice *s, bamm_arena_id dest);
void bamm_slice_sub(const bamm_slice *s, size_t start, size_t end, bamm_slice *out);
size_t bamm_slice_len(const bamm_slice *s);
void *bamm_slice_at(const bamm_slice *s, size_t elem_size, size_t index);
void bamm_slice_copy(const bamm_slice *dst, const bamm_slice *src, size_t elem_size);
// Append one element, reusing the slice backing when possible and growing
// in the backing storage's arena otherwise.
void bamm_slice_append(const bamm_slice *s, const void *value, size_t elem_size,
                       size_t elem_align, bamm_slice *out);
// Find a key in a table's key slice. key_kind 0 compares key_size raw bytes;
// key_kind 1 compares []u8 slice contents. Returns the matching index or len.
size_t bamm_table_find(const bamm_slice *keys, size_t key_size, int key_kind,
                       const void *key);

// --- builtin formatting and stdout -----------------------------------------

enum {
    BAMM_PIECE_STATIC = 0,
    BAMM_PIECE_SLICE = 1,
    BAMM_PIECE_SIGNED = 2,
    BAMM_PIECE_UNSIGNED = 3,
    BAMM_PIECE_F32 = 4,
    BAMM_PIECE_F64 = 5,
    BAMM_PIECE_BOOL = 6
};

// One template chunk or formatted value. Meaning of handle/a/b depends on kind:
//   STATIC:   a = pointer to bytes, b = length
//   SLICE:    storage = backing handle, a = offset, b = length
//   SIGNED:   a = sign-extended 64-bit value bits
//   UNSIGNED: a = 64-bit value bits
//   F32/F64:  a = pointer to a stack slot holding the raw value
//   BOOL:     a = 0 or 1
typedef struct bamm_piece {
    uint64_t kind;
    bamm_handle storage;
    uint64_t a;
    uint64_t b;
} bamm_piece;

// Format pieces into a new []u8 allocated in `dest`. Slice pieces are
// bounds-checked; dead storage panics. Empty output allocates a live
// zero-length handle in `dest`.
void bamm_format(bamm_arena_id dest, const bamm_piece *pieces, size_t count,
                 bamm_slice *out);

// Write a byte slice to stdout, optionally followed by a newline. Retries
// partial writes and ignores write errors.
void bamm_write_stdout(const bamm_slice *s, int newline);

// Report a failed assertion to stderr and terminate with exit status 1.
void bamm_assert_fail(const bamm_slice *msg);

#endif // BAMM_H
