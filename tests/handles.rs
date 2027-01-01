use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "monk-handles-{}-{}-{}",
        std::process::id(),
        id,
        name
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_program(name: &str, src: &str) -> Output {
    let dir = temp_dir(name);
    fs::write(dir.join("main.mk"), src).unwrap();
    let exe = env!("CARGO_BIN_EXE_monk");
    let compile = Command::new(exe)
        .current_dir(&dir)
        .arg("main.mk")
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let output: Output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .output()
        .unwrap();
    fs::remove_dir_all(&dir).unwrap();
    output
}

fn build_and_run(name: &str, src: &str) -> String {
    let output = run_program(name, src);
    assert!(
        output.status.success(),
        "program failed: status={} stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn qbe(src: &str) -> String {
    let dir = temp_dir("qbe");
    let path = dir.join("main.mk");
    fs::write(&path, src).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_monk"))
        .arg("--emit-qbe")
        .arg(&path)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(
        output.status.success(),
        "monk --emit-qbe failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn dynamic_slice_allocation_checks_size_before_multiplication_wraps() {
    let output = run_program(
        "overflow",
        r#"
--@ u64 u64
allocate n =
  xs := (new []i32 n)
  (len xs)
end
main =
  (println (allocate 4611686018427387905))
end
"#,
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("size overflow"));
}

#[test]
fn clone_copies_each_slice_field_independently() {
    let src = r#"
type pair =
  a []u8
  b []u8
end
main =
  bytes := (new []u8 "hello")
  original := (new pair bytes bytes)
  mut cloned := (clone original main)
  cloned.a[0] = 'H'
  (println cloned.a)
  (println cloned.b)
  (println original.a)
end
"#;
    assert_eq!(build_and_run("slice-clone", src), "Hello\nhello\nhello\n");
}

#[test]
fn indexed_slices_keep_their_descriptor_and_share_the_elements() {
    let src = r#"
main =
  mut words := ["first" "second"]
  saved := words[0]
  mut saved-mut := words[0]
  words[0][0] = 'F'
  words[0] = words[1]
  (println saved)
  (println saved-mut)
  (println words[0])

  a := (new []i32 [1 2])
  b := (new []i32 [3 4])
  mut rows := (new [][]i32 [a b])
  row := rows[0]
  rows[0][1] = 9
  rows[0] = rows[1]
  (println row[1])
  (println rows[0][1])
end
"#;
    assert_eq!(
        build_and_run("indexed-slices", src),
        "First\nFirst\nsecond\n9\n4\n"
    );
}

#[test]
fn field_stores_preserve_observed_defaults_and_resolve_fresh_storage_only() {
    let src = r#"
type card =
  name []u8
end
type holder =
  item card
end
--@ card void
set-name c =
  c.name = "fresh"
end
main =
  c := (new card)
  mut h := (new holder)
  original := h.item
  h.item = c
  (set-name c)
  (println (len original.name))
  (println h.item.name)
end
"#;
    assert_eq!(build_and_run("field-stores", src), "0\nfresh\n");
    let text = qbe(src);
    assert_eq!(text.matches("call $bamm_handle_region(").count(), 1);
}

#[test]
fn fresh_fields_use_the_same_destination_for_strings_and_byte_lists() {
    let src = r#"
type pair =
  first []u8
  second []u8
end
--@ pair
make-pair =
  mut p := (new pair)
  p.first = "ab"
  p.second = [99 100]
  p
end
main =
  p := (make-pair)
  (println p.first)
  (println p.second)
end
"#;
    assert_eq!(build_and_run("slice-fields", src), "ab\ncd\n");
    let text = qbe(src);
    assert_eq!(text.matches("call $bamm_alloc_in(").count(), 3);
    assert!(!text.contains("call $bamm_handle_region("));
}

#[test]
fn unused_globals_keep_initializer_effects_and_dependencies() {
    let src = r#"
--@ i32
seed = 42
--@ i32 i32
log n =
  (println n)
  n
end
--@ i32
side = (log seed)
--@ i32
unused = 71
main =
  (println "main")
end
"#;
    assert_eq!(build_and_run("global-effects", src), "42\nmain\n");
    assert!(!qbe(src).contains("$monk_g_unused"));
}

#[test]
fn indirect_results_reserve_the_largest_reachable_backing() {
    let src = r#"
type maker =
  fn i32 []u8
end
--@ i32 []u8
short-name n =
  "abc"
end
--@ i32 []u8
long-name n =
  "abcdefghijklmnopqrst"
end
--@ maker i32 []u8
forward make n =
  (make n)
end
main =
  x := (forward short-name 4)
  y := (forward long-name 4)
  (println x)
  (println y)
end
"#;
    assert_eq!(
        build_and_run("callback", src),
        "abc\nabcdefghijklmnopqrst\n"
    );
    assert_eq!(qbe(src).matches("=l alloc8 112\n").count(), 2);
}

#[test]
fn functions_referenced_only_by_global_initializers_and_as_values_are_emitted() {
    let src = r#"
type handler =
  fn i32 i32
end
--@ i32 i32
triple x =
  (* x 3)
end
--@ handler i32 i32
apply f x =
  (f x)
end
--@ i32
answer = (apply triple 14)
main =
  (println answer)
end
"#;
    assert_eq!(build_and_run("global-call", src), "42\n");
}

#[test]
fn handles_flow_through_options_results_and_formatting() {
    let src = r#"
type point =
  x i32
  y i32
end

union issue =
  bad i32
  empty
end

--@ i32 (option point)
some-point n =
  if (> n 0)
    (.some (point n (* n 2)))
  else
    .none
  end
end

--@ (option point) i32
point-total opt =
  match opt
  .some p
    (+ p.x p.y)
  .none
    -1
  end
end

--@ i32 (option point)
blank-option n =
  if (> n 0)
    (.some (point n (+ n 1)))
  else
    (new (option point))
  end
end

--@ i32 (result i32 issue)
checked n =
  if (< n 0)
    (.err (.bad n))
  else
    if (= n 0)
      (.err .empty)
    else
      .ok (* n 3)
    end
  end
end

--@ (result i32 i32) (result i32 i32)
twice r =
  n := r or fail
  .ok (* n 2)
end

--@ (result i32 issue) i32
issue-code r =
  match r
  .ok n
    n
  .err .bad v
    (+ 100 (abs v))
  .err .empty
    -7
  end
end

main =
  p1 := (some-point 3)
  p0 := (some-point 0)
  pblank := (blank-option 4)
  pnone := (blank-option 0)
  r1 := (checked 5)
  r0 := (checked 0)
  rneg := (checked -2)
  ok1 := (twice (.ok 9))
  bad1 := (twice (.err 4))
  fallback := p0 or (point 10 20)
  eq-ok := (and (= p1 p1) (= p0 pnone))
  eq-diff := (not (and (= p1 p0) (= r1 r0)))
  (println "opts {} {} {} {}"
    (point-total p1) (point-total p0) (point-total pblank) (point-total pnone))
  (println "eq {} {}" eq-ok eq-diff)
  (println "results {} {} {}"
    (issue-code r1) (issue-code r0) (issue-code rneg))
  ok-value := match ok1
  .ok n
    n
  .err e
    e
  end
  bad-code := match bad1
  .ok n
    n
  .err e
    (+ 1000 e)
  end
  (println "or {} fail {} {}" (+ fallback.x fallback.y) ok-value bad-code)
  bytes := (new []u8 "abcdef")
  mid := bytes[1:5]
  mut grow := (new [..]u8 0)
  (append grow 'x')
  (append grow 'y')
  fixed := (new []u8 "cd")
  (println "slices {} {} {} {} {}" (len mid) mid mid[0] grow fixed)
end
"#;
    assert_eq!(
        build_and_run("options", src),
        concat!(
            "opts 9 -1 9 -1\n",
            "eq true true\n",
            "results 15 -7 102\n",
            "or 30 fail 18 1004\n",
            "slices 4 bcde 98 xy cd\n",
        )
    );
}

#[test]
fn clone_copy_transmute_escape_and_invalidate_keep_handles_intact() {
    let src = r#"
type point =
  x i32
  y i32
end

type node =
  name []u8
  mark i32
  next (option node)
end

type (owning box) =
  label []u8
  points []point
end

--@ i32 box
make-box n =
  mut b := (new box)
  using b
    b.label = (new []u8 "box")
    b.points = (new []point n)
    mut i := 0
    while (< i n)
      b.points[i] = (point (+ i 1) (* i 10))
      i = (+ i 1)
    end
  end
  b
end

--@ []u8
escape-bytes =
  subregion scratch
    temp := (new []u8 "escaped")
    (escape temp)
  end
end

--@ i32 box
escape-box n =
  subregion scratch
    temp := (make-box n)
    (escape/deep temp)
  end
end

main =
  p := (point 1 2)
  mut q := (clone p main)
  q.x = 8
  cp := (point 3 4)
  mut cp2 := (copy cp main)
  cp2.y = 9
  (println "clone-copy {} {} {} {}" p.x q.x cp.x cp2.y)

  xs := (new []i32 [1 2 3])
  mut ys := (clone xs main)
  ys[0] = 9
  (println "slice-clone {} {}" xs[0] ys[0])

  mut pts := (new []point [(point 5 6) (point 7 8)])
  pts-clone := (clone pts main)
  pts[0] = (point 50 60)
  c0 := pts-clone[0]
  c1 := pts-clone[1]
  (println "handles-clone {} {}" c0.x c1.y)

  mut a := (new node (.name (new []u8 "a") .mark 1))
  mut b := (new node (.name (new []u8 "b") .mark 2))
  a.next = (.some b)
  b.next = (.some a)
  changed-name := (new []u8 "changed")
  region copied
    c := (clone a copied)
    match c.next
    .some d
      d.mark = 10
      match d.next
      .some e
        e.mark = 9
        b.name = changed-name
        (println "graph {} {} {}"
          c.name d.name (and (= e.mark 9) (= c.mark 9)))
      .none
        (println "graph bad")
      end
    .none
      (println "graph bad")
    end
  end

  outer := (escape-bytes)
  eb := (escape-box 3)
  (println "escape {} {} {}" (len outer) outer eb.label)
  (println "escaped-box {} {}" eb.points[0].x eb.points[2].y)

  fresh := (new point 11 12)
  region moved
    m := (transmute fresh moved)
    (println "transmute {} {}" m.x m.y)
  end

  raw := (new []u8 "move-slice")
  region moved-slice
    ms := (transmute raw moved-slice)
    (println "transmute-slice {} {}" (len ms) ms)
  end

  one := (new []u8 "gone")
  (invalidate one)
  two := (new node (.name (new []u8 "gone-node") .mark 0))
  (invalidate two)
  (println "invalidate ok")
end
"#;
    assert_eq!(
        build_and_run("movement", src),
        concat!(
            "clone-copy 1 8 3 9\n",
            "slice-clone 1 9\n",
            "handles-clone 5 8\n",
            "graph a b true\n",
            "escape 7 escaped box\n",
            "escaped-box 1 20\n",
            "transmute 11 12\n",
            "transmute-slice 10 move-slice\n",
            "invalidate ok\n",
        )
    );
}

#[test]
fn handles_span_entry_chunks_and_reuse_after_arena_close() {
    let src = r#"
type cell =
  value i32
end

main =
  mut total := 0
  mut i := 0
  while (< i 1300)
    c := (new cell i)
    total = (+ total c.value)
    i = (+ i 1)
  end
  region tmp
    mut j := 0
    while (< j 1100)
      v := (new cell (+ j 1))
      total = (+ total v.value)
      j = (+ j 1)
    end
  end
  mut k := 0
  while (< k 1200)
    n := (new cell 1)
    total = (+ total n.value)
    k = (+ k 1)
  end
  (println "entries {}" total)
end
"#;
    assert_eq!(
        build_and_run("entries", src),
        "entries 1451100\n"
    );
}

#[test]
fn qbe_uses_aggregate_handle_type_and_return_abi() {
    let text = qbe(
        r#"
type point =
  x i32
  y i32
end

--@ i32 (option point)
maybe n =
  if (> n 0)
    (.some (point n n))
  else
    .none
  end
end

--@ []u8 []u8
same bytes =
  bytes
end

main =
  p := (maybe 1) or (point 0 0)
  xs := (new []i32 2)
  (println "{} {} {}" (same "ok") p.x (len xs))
end
"#,
    );
    assert!(text.contains("type :bamm_handle = { l, l }"));
    assert!(text.contains("function :bamm_handle $monk_fn_"));
    assert!(text.contains("=:bamm_handle call $bamm_alloc_array_in"));
}


#[test]
fn constructors_use_independent_caller_storage_across_calls() {
    let source = r#"
type point =
  a i32
  b i32
end
type card =
  name []u8
  p point
end
--@ i32 i32 point
new-point a b =
  (point a b)
end
--@ i32 point
local n =
  p := (point n n)
  p
end
--@ i32 []u8
label x =
  if (> x 0)
    "plus"
  else
    "minus"
  end
end
--@ i32 card
make x =
  (card (label x) (new-point x 5))
end
--@ i32 card
region-card x =
  mut c := (new card)
  c.name = "abc"
  c.p = (point x 55)
  c
end
--@ i32 point
recursive n =
  if (= n 0)
    (point 1 2)
  else
    (recursive (- n 1))
  end
end
main =
  a := (make 1)
  b := (make -1)
  c := (region-card 7)
  p := (local 3)
  q := (recursive 40)
  (println "{} {} {} {} {} {} {} {}" a.name a.p.a b.name b.p.a c.name c.p.a p.b q.a)
end
"#;
    assert_eq!(build_and_run("caller-storage", source), "plus 1 minus -1 abc 7 3 1\n");
}

#[test]
fn stack_slots_are_reused_without_aliasing_array_elements() {
    let source = r#"
type item =
  n i32
end

--@ i32 [2]item
items n =
  mut a := ([2]item)
  a[0].n = n
  a[1].n = (+ n 1)
  a
end

main =
  a := (items 20)
  b := (items 30)
  mut i := 0
  while (< i 20000)
    mut bytes := ([4096]u8)
    bytes[4095] = 'x'
    i = (+ i 1)
  end
  (println "{} {} {} {}" a[0].n a[1].n b[0].n b[1].n)
end
"#;
    assert_eq!(build_and_run("reuse", source), "20 21 30 31\n");
}

#[test]
fn implicit_option_uses_caller_storage() {
    let source = r#"
--@ i32 (option i32)
wrap n =
  n
end

main =
  first := (wrap 10)
  second := (wrap 99)
  a := first or 0
  b := second or 0
  (println "{} {}" a b)
end
"#;
    assert_eq!(build_and_run("implicit-option", source), "10 99\n");
}

#[test]
fn checkpoint_uses_the_selected_arena_and_preserves_other_regions() {
    let src = r#"
type point =
  x i32
end
type holder =
  p point
  xs [..]i32
end
--@ i32 point
mk n =
  (point n)
end
main =
  mut a := (new holder)
  region other
    a.p = (mk 11)
    mut b := (new holder)
    using main
      subregion scratch
        b.p = (mk 22)
        (append b.xs 33)
        c := (clone b.p other)
      end
    end
    (println "{} {}" b.p.x b.xs[0])
  end
  (println "{}" a.p.x)
end
"#;
    assert_eq!(build_and_run("selected-checkpoint", src), "22 33\n11\n");
}

#[test]
fn deep_escape_preserves_graph_identity_and_shared_backings() {
    let source = r#"
type node =
  value i32
  next (option node)
end
type graph =
  root node
  again node
  short []node
  tail []node
  full []node
  outer node
end
--@ node graph
make outside =
  subregion s
    trash := (new []u8 3)
    mut a := (new node (.value 10))
    mut b := (new node (.value 20))
    a.next = (.some b)
    b.next = (.some a)
    mut values := (new [..]node 0)
    mut i := 0
    while (< i 8)
      (append values (new node (.value i)))
      i = (+ i 1)
    end
    g := (new graph a a values[0:1] values[6:8] values[0:8] outside)
    (escape/deep g)
  end
end
main =
  old := (new node (.value 7))
  mut g := (make old)
  overwrite := (new []u8 4096)
  g.again.value = 42
  g.tail[0].value = 66
  (println "{} {} {} {} {}" g.root.value g.short[0].value g.full[6].value g.full[7].value g.outer.value)
  match g.root.next
  .some b
    match b.next
    .some a
      a.value = 77
      (println "{} {}" b.value g.again.value)
    .none
      (println "missing root")
    end
  .none
    (println "missing child")
  end
end
"#;
    assert_eq!(build_and_run("escape-graph", source), "42 0 66 7 7\n20 77\n");
    assert!(qbe(source).contains("$monk_trace_"));
}

#[test]
fn deep_escape_traces_only_the_active_variant_and_visits_owned_storage() {
    let source = r#"
type point =
  x i32
end
union choice =
  number i64
  item point
end
type (owning packet) =
  values []choice
  answer (result point i32)
  opt (option []point)
  fixed [2]point
end
--@ packet
make =
  subregion s
    tmp := (new []u8 9)
    child := (new point 81)
    mut p := (new packet)
    using p
      p.values = (new []choice [(.number 1234) (.item child)])
    end
    p.answer = (.ok (new point 82))
    p.opt = (.some (new []point [(new point 83)]))
    p.fixed[1] = (new point 84)
    (escape/deep p)
  end
end
main =
  p := (make)
  match p.values[0]
  .number n
    (println "{}" n)
  .item x
    (println "wrong")
  end
  match p.values[1]
  .number n
    (println "wrong")
  .item x
    (println "{}" x.x)
  end
  match p.answer
  .ok x
    (println "{}" x.x)
  .err code
    (println "wrong")
  end
  match p.opt
  .some ps
    (println "{} {}" ps[0].x p.fixed[1].x)
  .none
    (println "wrong")
  end
end
"#;
    assert_eq!(build_and_run("escape-variants", source), "1234\n81\n82\n83 84\n");
}

#[test]
fn recursive_deep_escape_warns_and_runs() {
    let source = r#"
type point =
  x i32
end
--@ i32 point
build n =
  if (> n 0)
    subregion s
      item := (build (- n 1))
      (escape/deep item)
    end
  else
    (new point 5)
  end
end
main =
  p := (build 4)
  (println "{}" p.x)
end
"#;
    let dir = temp_dir("recursive-warning");
    fs::write(dir.join("main.mk"), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_monk"))
        .current_dir(&dir)
        .args(["check", "main.mk"])
        .output()
        .unwrap();
    fs::remove_dir_all(&dir).unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(stderr.contains("escape/deep in recursion"), "{stderr}");
    assert_eq!(build_and_run("recursive-escape", source), "5\n");
}

#[test]
fn escape_preserves_precheckpoint_handles_and_empty_options() {
    let source = r#"
type point =
  x i32
end
--@ point point
keep p =
  subregion s
    tmp := (new point 0)
    (escape p)
  end
end
--@ (option point)
empty =
  subregion s
    tmp := (new point 0)
    missing := (new (option point))
    (escape/deep missing)
  end
end
main =
  old := (new point 9)
  mut alias := (keep old)
  alias.x = 47
  subregion s
    same := (escape/deep old)
  end
  p := (empty) or old
  (println "{}" p.x)
end
"#;
    assert_eq!(build_and_run("escape-older", source), "47\n");
}

#[test]
fn older_stack_results_keep_caller_backing_through_escape() {
    let source = r#"
type point =
  x i32
end
--@ i32 point
build n =
  older := (point n)
  subregion s
    scratch := (new point 0)
    (escape older)
  end
end
main =
  first := (build 11)
  second := (build 22)
  (println "{} {}" first.x second.x)
end
"#;
    assert_eq!(build_and_run("escape-stack", source), "11 22\n");
    assert_eq!(build_and_run("deep-escape-stack", &source.replace("(escape older)", "(escape/deep older)")), "11 22\n");
}

#[test]
fn deep_escape_follows_a_nested_owners_storage() {
    let source = r#"
type point =
  x i32
end
type (owning packet) =
  values []point
end
type box =
  inner packet
end
main =
  subregion s
    child := (new point 81)
    mut p := (new packet)
    using p
      p.values = (new []point [child])
    end
    b := (new box p)
    out := (escape/deep b)
    overwrite := (new []u8 4096)
    (println "{}" out.inner.values[0].x)
  end
end
"#;
    assert_eq!(build_and_run("escape-nested-owner", source), "81\n");
}

#[test]
fn specialized_deep_escape_cannot_hide_a_function_handle() {
    let source = r#"
type callback =
  fn i32 i32
end
type (box t) =
  value t
end
--@ i32 i32
inc n =
  (+ n 1)
end
--@ (t type) (v t)
wrap t v =
  subregion s
    b := (new (box t) v)
    (escape/deep b)
  end
end
main =
  b := (wrap callback inc)
end
"#;
    let program = monk::parse(source).unwrap();
    let checked = monk::check_typed(&program).unwrap();
    let message = monk::lower(&program, &checked).unwrap_err();
    assert!(message.contains("function handles"), "{message}");
}

#[test]
fn deep_transmute_preserves_external_children_and_shared_views() {
    let source = r#"
type point =
  x i32
end
type graph =
  outside point
  full [..]point
  first []point
  tail []point
end
type holder =
  saved graph
end
main =
  region long
    mut outside := (new point 15)
    mut h := (new holder)
    region scratch
      mut root := (new graph (.outside outside))
      (append root.full (new point 40))
      (append root.full (new point 41))
      (append root.full (new point 42))
      root.first = root.full[0:1]
      root.tail = root.full[1:3]
      h.saved = (transmute/deep root long)
    end
    outside.x = 16
    h.saved.tail[0] = (new point 99)
    h.saved.first[0].x = 20
    (println "{} {} {} {}" h.saved.outside.x h.saved.full[0].x h.saved.full[1].x h.saved.tail[1].x)
  end
end
"#;
    assert_eq!(build_and_run("move-views", source), "16 20 99 42\n");
}

#[test]
fn deep_transmute_rewrites_a_cycle_through_owned_storage() {
    let source = r#"
type (owning node) =
  x i32
  next (option node)
  children []node
end
type holder =
  saved node
end
main =
  region long
    mut h := (new holder)
    region scratch
      mut n := (new node (.x 1))
      n.next = (.some n)
      using n
        n.children = (new []node [n])
      end
      h.saved = (transmute/deep n long)
    end
    h.saved.children[0].x = 72
    match h.saved.next
    .some again
      (println "{} {}" h.saved.x again.x)
    .none
      (println "missing")
    end
  end
end
"#;
    assert_eq!(build_and_run("move-cycle", source), "72 72\n");
}

#[test]
fn moves_trace_table_values_and_active_union_payloads() {
    let source = r#"
type point =
  x i32
end
union item =
  number i64
  value point
end
type graph =
  rows (table i32 item)
  choice item
end
type holder =
  saved graph
end
main =
  region long
    mut h := (new holder)
    region short
      mut g := (new graph (.choice (.value (new point 22))))
      g.rows[1] = (.value (new point 31))
      g.rows[2] = (.number 100)
      h.saved = (transmute/deep g long)
    end
    match h.saved.choice
    .number n
      (println "wrong")
    .value p
      (println "{}" p.x)
    end
    match h.saved.rows[1]
    .some row
      match row
      .number n
        (println "wrong")
      .value p
        (println "{}" p.x)
      end
    .none
      (println "missing")
    end
  end
end
"#;
    assert_eq!(build_and_run("move-table", source), "22\n31\n");
    assert_eq!(build_and_run("clone-table", &source.replace("transmute/deep", "clone")), "22\n31\n");
}

#[test]
fn clone_reconnects_a_cycle_back_to_its_root_slice() {
    let source = r#"
type node =
  x i32
  next []node
end
main =
  mut values := (new []node 1)
  values[0].x = 10
  values[0].next = values
  region target
    mut cloned := (clone values target)
    cloned[0].next[0] = (new node (.x 20))
    (println "{} {}" cloned[0].x values[0].x)
  end
end
"#;
    assert_eq!(build_and_run("clone-cycle-slice", source), "20 10\n");
}

#[test]
fn deep_transmute_preserves_an_enclosing_stack_child() {
    let source = r#"
type point =
  x i32
end
type pair =
  left point
  right point
end
main =
  mut outer := (point 7)
  region destination
    p := (pair outer (point 2))
    moved := (transmute/deep p destination)
    outer.x = 8
    (println "{} {}" moved.left.x moved.right.x)
  end
end
"#;
    assert_eq!(build_and_run("move-stack", source), "8 2\n");
}

#[test]
fn shallow_movement_retains_an_older_child_after_the_source_closes() {
    let source = r#"
type point =
  x i32
end
type pair =
  left point
  right point
end
type holder =
  saved pair
end
main =
  region long
    mut h := (new holder)
    mut old := (new point 15)
    region short
      p := (new pair old old)
      h.saved = (OP p long)
    end
    old.x = 16
    (println "{} {}" h.saved.left.x h.saved.right.x)
  end
end
"#;
    for form in ["copy", "transmute"] {
        assert_eq!(build_and_run(form, &source.replace("OP", form)), "16 16\n");
    }
}
