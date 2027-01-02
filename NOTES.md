# Notes

## Task 1: split `src/check.rs` (done)

`src/check.rs` now keeps the public API, type model, `Checker` state and
inference driver, and shared free helpers. The checker methods were moved,
one module per commit, into `src/check/` using line-range cuts.

### Modules

- `src/check.rs` — public API, core types, `Checker`/`Infer` driver, free helpers:
  `check`, `check_typed`, `check_all`, `Int`/`Ty` helpers, `Infer::{fresh,
  checkpoint, whnf, occurs, bind, rollback, resolve}`, `Checker::{new, resolved,
  whnf, fresh, unify_types, instantiate_generic, instantiate,
  generalize_with_vars, env_free_infer, generalize_except, run, clear_typed,
  normalize_ty, normalize_call, finish_typed}`, `expr_path`,
  `positional_field_indexes`, `expr_references_name`, `lvalue_root`, `has_ptr`,
  `expr_fresh_ptr`, `int_literal_type`, `float_literal_type`, `is_void`,
  `is_cast_scalar`, `creates_value`, `has_generic`, `has_unknown`,
  `has_unresolved`, `collect_free_infer`, `replace_infer`, `subst_for`,
  `substitute`, `format_variants`, `is_reserved_name`, `builtin_type_name`,
  `primitive_type`, `sig_value_ty`.
- `src/check/collect.rs` — declarations, type resolution, signatures, top-level
  orchestration: `signature_snapshot`, `collect_types`, `add_module`, `error`,
  `reject_reserved`, `declare_type`, `resolve_types`, `zero_value_cycles`,
  `resolve_type`, `resolve_named_type`, `resolve_apply`, `collect_externs`,
  `extern_abi_type`, `collect_values`, `check_top_level_lets`, `parse_sig`,
  `instantiate_sig_for_body`, `generalize_sig_with_vars`, `check_bodies`,
  `report_unresolved_type`, `validate_local_types`, `validate_final_types`.
- `src/check/body.rs` — function bodies, blocks, statements, bindings, variables,
  lvalues, expression dispatch: `check_fn`, `block`, `block_with_dest`,
  `block_in_place_with_dest`, `block_contents`, `new_storage`,
  `binding_storage`, `binding_annotation`, `check_binding`, `stmt`, `bind`,
  `refine`, `lookup_var`, `lookup_var_at`, `outside_loop`, `note_capture`,
  `expr_handle_origin_info`, `expr_handle_origin`, `mark_aliased`, `var_mut`,
  `expr_self_ref`, `moved_message`, `lvalue`, `lvalue_info`, `lvalue_inner`,
  `expr_with_dest`, `expr`.
- `src/check/storage.rs` — value region tracking, summary origins, store
  outlives: `region_value_ty`, `is_inline_scalar_ty`, `is_unboxed_option`,
  `push_region`, `push_regions`, `set_last_region`, `set_last_regions`,
  `push_origin`, `extend_origins`, `value_origins`, `append_expr_full`,
  `block_result_expr`, `inline_fresh_expr`, `record_value_regions`,
  `finish_value_regions`, `closure_param_handle_name`,
  `check_closure_handle_store`, `callee_alloc_expr`, `load_origins`,
  `storage_origin`, `summary_param_index`, `summary_alloc_origin`,
  `rewrite_origin`, `summary_origins_of`, `record_summary_store`,
  `record_summary_store_pair`, `record_summary_value_store`,
  `record_alloc_summary_store`, `record_summary_invalidate`,
  `apply_summary_call`, `possible_places_at`, `store_source_parts`,
  `ensure_store_regions_outlive`, `ensure_store_outlives_many`,
  `ensure_store_outlives`, `mark_store_self_ref`, `record_store_root`,
  `arg_storage_region`, `loaded_out_metadata`, `summary_origin_regions`,
  `map_summary_dest`, `map_summary_value`, `apply_summary_stores`.
- `src/check/typing.rs` — expression typing, lists/names, fields/elements, type
  expectations: `size_expr`, `expr_inner`, `list_expr`, `merge_list_elem`,
  `name_expr`, `expect`, `compatible_directional`, `typed_handle_value`,
  `check_typed_handle_arg`, `table_types`, `valid_table_key`, `field_type`,
  `element_type`.
- `src/check/control.rs` — slices, `or`/`if`/`while`/`match`, patterns, state
  merge: `slice_expr`, `or_expr`, `capture_state`, `restore_state`,
  `merge_states`, `if_expr`, `join`, `while_expr`, `match_expr`, `bind_pattern`,
  `matching_variant_owners`, `instantiate_variant_owner`, `variants_of`,
  `check_exhaustive`, `patterns_exhaust`.
- `src/check/regions.rs` — region graph/stack, region forms, closures, error
  regions, ownership/handle traits: `reset_regions`, `recompute_depths`,
  `ensure_required_region`, `required_region_name`, `active_region_id`,
  `current_region`, `current_lifetime`, `push_block_lifetime`,
  `pop_block_lifetime`, `fresh_regions`, `is_dynamic_region`,
  `is_copyable_value_ty`, `region_parent`, `region_label`,
  `push_region_node`, `is_ancestor`, `scan_regions`, `scan_block_regions`,
  `scan_expr_regions`, `region_expr`, `subregion_expr`, `using_expr`,
  `require_region`, `closure_expr`, `check_error_propagation`,
  `check_error_region`, `region_outlives_fn`, `owns`, `has_owning`,
  `has_owning_seen`, `has_handle`.
- `src/check/values.rs` — special forms, casts, constructors, `new`,
  append/map: `special_form`, `cast_expr`, `product_fields`,
  `check_initializer_value`, `new_expr`, `check_initializer_arg_unknown`,
  `top_level_array_ty`, `append_expr`, `map_expr`.
- `src/check/movement.rs` — movement forms, child lifetimes, graph alias
  checks and movement effects at call sites.
- `src/check/mutation.rs` — destinations, moves, invalidation:
  `check_destination`, `take_source`,
  `var_points_into_storage`, `var_stores_into_storage`, `invalidate_storage`,
  `invalidate_source`, `invalidate_expr`.
- `src/check/escape.rs` — flatness, traceability, child lifetimes, escape
  and recursion warnings.
- `src/check/builtins.rs` — builtins, formatting, numeric/compare/equality, FFI/
  extern calls: `builtin_call`, `print_call`, `assert_call`, `format_call`,
  `check_format_call`, `check_format_arg`, `format_value_ok`,
  `numeric_builtin_call`, `check_arity`, `len_call`, `table_entries_call`,
  `arith_call`, `numeric_unify`, `numeric_result`, `widen_int`,
  `comparison_numeric`, `comparable_types`, `compare_call`, `equality_call`,
  `bool_call`, `not_call`, `expr_as_type`, `ffi_intrinsic`, `extern_call`.
- `src/check/calls.rs` — call resolution/signatures/results, consume, function
  values, variants/constructors: `call`, `array_constructor`,
  `satisfy_requirements`, `argument_own_regions`, `call_result_regions`,
  `return_region_id`, `call_sig`, `consume_arg`, `callable`, `call_value`,
  `fn_ty`, `compatible`, `variant_expr`, `construct`.

### Verification

`cargo test` passed with the same results after every module move
(7 + 4 + 94 + 1 + 13 + 15 + 5 + 6 + 21 + 2 + 5 + 46 + 4 passing, 1 ignored).

## Task 2: call results built on the wrong side (done)

- `Summary` records fresh vs region returns (`fresh_returns`, `returns`),
  and fresh vs region stores (`fresh_stores`, `region_stores`). Branch
  summaries union both kinds; callers apply both rules when branches mix.
- Fresh call results follow literal rules: bound to a name they live to the
  end of the block; stored straight into a region value they build in that
  region; stored straight into a parameter they require a dynamic argument.
  Results allocated with `new` remain region values.
- Variant summaries keep both the fresh wrapper and region-backed payload
  origins; match payload extraction uses stored payload regions. Returning a
  fresh literal with copyable payload from the return tail is allowed.
- Added soundness tests covering the three rejections, dynamic-parameter
  acceptance, region-destination building, nested wrappers, `new` results,
  mixed returns, `or fail`, and matched fresh result payload returns.
- Verified: full `cargo test` passes (14/0/4/94/1/13/0+1 ignored/15/5/6/21/2/
  5/56/4), `make test` and `make test-sanitize` pass.

Unrelated pre-existing working-tree edits in `bamm.c`, `proposals.md`, and
`tests/test_bamm.c` were left untouched during Task 2.

## Task 3 (done)

- Added allocation checks in `src/check/allocations.rs`. An open subregion
  blocks allocation in its dynamic parent, including through named regions,
  parameter stores, slice growth, table insertion and callbacks. An escape
  in one branch leaves the checkpoint open on other paths.
- Function summaries propagate allocation destinations through calls. A
  function parameter with an unknown callback uses the union of matching
  function signatures. This can conservatively reject a safe callback.
- Removed side arenas and `bamm_outer_arena`. QBE now passes the selected
  target to `bamm_subarena_open_in` so a named `using` checkpoints the
  correct arena. The existing C entry point still uses the current target.
- The fuzzer models suspended parent arenas and generates fresh point
  stores and scalar appends. Added checker, runtime and end-to-end tests.
- Full `cargo test` passed (255 passed, one ignored). The separate 50,000
  program fuzz run accepted 39,600 and found no counterexamples. The final
  10,000-program rerun accepted 7,894 with no counterexamples. A 100-program
  runtime comparison agreed on all 78 accepted programs.
- `make -B CC=clang test test-sanitize` and the handle integration tests
  passed with ASan and UBSan using 0xA5 free fill. GCC's sanitizer libraries
  were missing on this machine. QBE 1.2 was built under `/tmp/monk-qbe`.

## Task 4 (done)

- Flat `escape` checks the allocation for embedded handles. Both forms
  close the checkpoint and return older handles unchanged. An older
  binding keeps its lifetime and an alias gains no creator rights.
- `src/qbe/trace.rs` generates per-type callbacks for products, active
  union, option and result payloads, arrays and whole slice backings.
  Closures, function handles and tables are rejected. When a generic
  parameter hides one of these types, lowering checks it at specialization.
- BAMM traces cycles and shared children with a worklist, then compacts
  survivors oldest first using `memmove`. Entries and serials stay stable.
  Survivor storage stays in place and transfers to the parent scope.
  Unmarked entries and their storage are invalidated. Entry slots through
  the last survivor stay reserved.
- The checker follows named children for later mutations and reports
  short-lived dependencies. Direct and mutual recursion through named
  calls produce a nonfatal warning for `escape/deep`.
- Full `cargo test` passed (269 passed, one ignored). Both C targets
  in `make -B CC=clang test test-sanitize` passed. The profiling runtime
  and the 23 handle integration tests also passed with Clang ASan and
  UBSan. Sanitizer runs used `free_fill_byte=165:max_free_fill_size=1048576`.
  `git diff --check` passed.

## Task 5 (done)

- Committed Tasks 3 and 4 as `852835f`.
- The checker validates child lifetimes for shallow copies and moves,
  including implicit defaults and tied storage. A shallow slice copy keeps
  the backing shared. Function summaries carry movement checks through
  consuming wrappers, including moves to callee-private regions.
- Deep moves reject possible outside references, including named children,
  captured aliases, views and shallow copies. This check is conservative.
  A live binding can block a move even if its last use has passed.
- `bamm_transmute_graph` uses generated traces to discover entries in the
  source scope. It transfers owned storage, moves source entries and then
  rewrites handles through an old-to-new map. Outer children and slice
  offsets survive. Stack cleanup slots distinguish enclosing blocks.
- Deep moves trace tables and active payloads. Function handles and
  closures inside a deep move remain unsupported by trace generation.
  Clone tracks active slice views to reconnect cycles while keeping
  separate sibling views independent.
- Full `cargo test` passed (289 passed, one ignored). The separate
  10,000-program checker fuzzer accepted 7,894 with no counterexamples.
  `make -B CC=clang test test-sanitize` passed, including a 20,000-entry
  cyclic graph. The profiling runtime and all 29 handle tests passed
  under Clang ASan and UBSan with 0xA5 free fill. `git diff --check` passed.

## Task 6 (done)

- Committed Task 5 as `300e1e6`. The existing runtime already had chunked
  entry stacks, destination scopes, storage tied to the owner's birth
  scope, zeroing at allocation and overlapping escape via `memmove`.
- Closing a checkpoint now resets its watermarks and invalidates the scope
  in constant time in both builds. Serials and generations keep increasing
  across runtime restarts. The profiler groups live counts by scope and
  allocation site and transfers counts when a survivor escapes.
- Closed storage becomes inaccessible immediately. While cleanup is pending,
  storage lookups check ancestor tokens. Normal allocations reclaim retired
  arenas incrementally. Profiling drains pending work before the next
  handle allocation to preserve peaks. Statistics, leak checks and shutdown
  also drain pending work.
- Checkpoint tests recorded zero entry visits and zero arena destructions
  during close with over 8,000 entries and 34 owned arenas. Tests also
  cover nested storage during cleanup, stale arena IDs, slot reuse, zeroing,
  overlapping escape, profile totals and restart generations.
- Full `cargo test` passed (290 passed, one ignored). Both runtime builds
  passed `make -B CC=clang test`. The C suites and all 29 handle integration
  tests passed under Clang ASan and UBSan with 0xA5 free fill.

## Task 7 (done)

- `MONK_POISON=1` fills dead stack slots and destroyed arena storage with
  `0xA5`. `bamm_poison` is a no-op unless enabled; arena destruction, subarena
  close and escape-tail trimming poison reclaimed bytes. QBE emits
  `bamm_poison` calls at lexical scope exits, keeping live results and the
  stack backing they depend on (including call results and copied slice
  headers) unpoisoned. The root scope is poisoned just before return.
- Added `tests/fuzz_run.rs` and `tests/fuzz_run/{value,interp,gen}.rs`. The
  driver parses, checks, skips rejected programs, predicts stdout with an
  interpreter that never frees, lowers, builds, and runs each accepted program
  with `MONK_POISON=1`. Failures to lower, crashes and stdout mismatches are
  reported as counterexamples. It reports accepted counts for every source,
  destination, context, type, move and callee argument choice and fails if any
  count is zero. `tests/fuzz.rs` is unchanged.
- Added poison tests in `tests/test_bamm.c` and `tests/qbe_stack.rs`, including
  a regression for stack-backed call results surviving branch-scope poison.
- Verified `FUZZ_ITERS=120` with seeds 1 and 2 (0 failures, all choices
  accepted). On a temporary pre-Task 2 checker build (`7fb8e9a` checker with
  current lowering/runtime/poison), the three special cases were accepted and
  reported as runtime failures with tags `task2-fresh-call-loop-append`,
  `task2-bound-call-result-param-field` and
  `task2-direct-call-result-stack-param-field`.
- Full `cargo test`, `make -B test test-sanitize` and `git diff --check` pass.

## Remaining tasks

- None.
