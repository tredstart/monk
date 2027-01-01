use monk::{check, parse};

const PRE: &str = r#"
type node =
  name []u8
  next (option node)
end

type (owning list) =
  head (option node)
end

--@ node node void
put x y =
  x.next = (.some y)
end

--@ []u8 void
say x =
end
"#;

fn errors(body: &str) -> Vec<String> {
    let src = format!("{PRE}\n{body}\n");
    let program = parse(&src).expect("parse");
    check(&program).into_iter().map(|e| e.message).collect()
}

fn rejects(body: &str) {
    assert!(!errors(body).is_empty(), "unsound program was accepted");
}

fn accepts(body: &str) {
    assert_eq!(errors(body), Vec::<String>::new());
}

#[test]
fn local_passed_to_storing_callee() {
    rejects(r#"
--@ node void
outer x =
  mut fresh := (new node)
  (put x fresh)
end

main =
  region long
    mut o := (new node)
    region short
      (outer o)
    end
  end
end"#);
}

#[test]
fn write_through_returned_handle() {
    rejects(r#"
--@ node (option node)
next-of h =
  h.next
end

main =
  region long
    mut m := (new node)
    region short
      mut h := (new node)
      h.next = (.some m)
      mut x := (new node)
      match (next-of h)
      .some a
        a.next = (.some x)
      .none
        (say "n")
      end
    end
  end
end"#);
}

#[test]
fn returned_head_outlives_invalidate() {
    rejects(r#"
--@ list (option node)
first l =
  l.head
end

main =
  mut l := (new list)
  using l
    mut n := (new node)
    n.name = "a"
  end
  l.head = (.some n)
  got := (first l)
  (invalidate l)
  match got
  .some a
    (say a.name)
  .none
    (say "n")
  end
end"#);
}

#[test]
fn self_cycle_made_by_call() {
    rejects(r#"
main =
  region long
    mut keep := (new node)
    region short
      mut v := (new node)
      (put v v)
      mut c := (clone v long)
      match c.next
      .some a
        keep.next = (.some a)
      .none
        (say "n")
      end
      (invalidate c)
    end
  end
end"#);
}

#[test]
fn legal_short_points_at_long() {
    accepts(r#"
main =
  region long
    mut o := (new node)
    region short
      mut x := (new node)
      (put x o)
    end
  end
end"#);
}

#[test]
fn legal_cycle_in_one_region() {
    accepts(r#"
main =
  mut a := (new node)
  mut b := (new node)
  (put a b)
  (put b a)
end"#);
}

#[test]
fn load_after_direct_store_uses_stored_origin() {
    rejects(r#"
--@ node node void
f v0 v1 =
  v0.next = (.some v1)
  match v0.next
  .some v
    v.name = (new []u8 "zz")
  .none
    (say "-")
  end
end

main =
  mut long := (new node)
  region short
    mut s := (new node)
    (f s long)
  end
end"#);
}

#[test]
fn load_after_callee_store_uses_stored_origin() {
    rejects(r#"
--@ node (option node)
next-of h =
  h.next
end

--@ node node void
f v0 v1 =
  v0.next = (.some v1)
  match (next-of v0)
  .some v
    v.name = (new []u8 "zz")
  .none
    (say "-")
  end
end

main =
  mut long := (new node)
  region short
    mut s := (new node)
    (f s long)
  end
end"#);
}

#[test]
fn load_after_put_uses_stored_origin() {
    rejects(r#"
--@ node node void
f v0 v1 =
  (put v0 v1)
  match v0.next
  .some v
    v.name = (new []u8 "zz")
  .none
    (say "-")
  end
end

main =
  mut long := (new node)
  region short
    mut s := (new node)
    (f s long)
  end
end"#);
}

#[test]
fn loop_load_before_store_uses_stored_origin() {
    rejects(r#"
--@ node node void
f v0 v1 =
  mut done := false
  while (not done)
    match v0.next
    .some v
      v.name = (new []u8 "zz")
    .none
      (say "-")
    end
    v0.next = (.some v1)
    done = true
  end
end

main =
  mut long := (new node)
  region short
    mut s := (new node)
    (f s long)
  end
end"#);
}

#[test]
fn legal_store_into_stored_origin_in_same_region() {
    accepts(r#"
--@ node node void
f v0 v1 =
  v0.next = (.some v1)
  match v0.next
  .some v
    v.name = (new []u8 "zz")
  .none
    (say "-")
  end
end

main =
  region same
    mut long := (new node)
    mut s := (new node)
    (f s long)
  end
end"#);
}

#[test]
fn direct_store_case_from_fuzzer_is_rejected() {
    rejects(r#"
--@ node node void
f v0 v1 =
  v0.next = (.some v1)
  match v0.next
  .some v
    v.name = (new []u8 "zz")
  .none
    (say "-")
  end
end

main =
  mut long := (new node)
  region short
    mut s := (new node)
    (f s long)
  end
  (say long.name)
end"#);
}

#[test]
fn load_from_local_origin_uses_stored_origin() {
    rejects(r#"
--@ node void
f v1 =
  mut x := (new node)
  x.next = (.some v1)
  match x.next
  .some v
    v.name = (new []u8 "zz")
  .none
    (say "-")
  end
end

main =
  mut long := (new node)
  region short
    (f long)
  end
end"#);
}

#[test]
fn load_from_storage_origin_uses_stored_origin() {
    rejects(r#"
--@ list node void
f l v =
  using l
    mut x := (new node)
    x.next = (.some v)
    match x.next
    .some y
      y.name = (new []u8 "zz")
    .none
      (say "-")
    end
  end
end

main =
  mut long := (new node)
  region short
    mut l := (new list)
    (f l long)
  end
end"#);
}

#[test]
fn new_initializer_store_is_rejected() {
    rejects(r#"
--@ node void
f v1 =
  mut h := (new node (.next (.some v1)))
  match h.next
  .some v
    v.name = (new []u8 "zz")
  .none
    (say "-")
  end
end

main =
  mut long := (new node)
  region short
    (f long)
  end
end"#);
}

#[test]
fn bare_constructor_store_is_rejected() {
    rejects(r#"
--@ node void
f v1 =
  mut h := (node "x" (.some v1))
  match h.next
  .some v
    v.name = (new []u8 "zz")
  .none
    (say "-")
  end
end

main =
  mut long := (new node)
  region short
    (f long)
  end
end"#);
}

#[test]
fn slice_literal_store_is_rejected() {
    rejects(r#"
--@ node void
f v1 =
  mut xs := [v1]
  mut h := xs[0]
  h.name = (new []u8 "zz")
end

main =
  mut long := (new node)
  region short
    (f long)
  end
end"#);
}

#[test]
fn append_store_is_rejected() {
    rejects(r#"
--@ node void
f v1 =
  mut xs := (new [..]node 0)
  (append xs v1)
  mut h := xs[0]
  h.name = (new []u8 "zz")
end

main =
  mut long := (new node)
  region short
    (f long)
  end
end"#);
}

#[test]
fn invalidate_outer_binding_in_loop_is_rejected() {
    rejects(r#"
main =
  mut v := (list .none)
  mut i := 0
  while (< i 2)
    (invalidate v)
    i = (+ i 1)
  end
end"#);
}

#[test]
fn consume_outer_binding_in_loop_is_rejected() {
    rejects(r#"
--@ list void
release (consume v) =
  (invalidate v)
end

main =
  mut v := (list .none)
  mut i := 0
  while (< i 2)
    (release v)
    i = (+ i 1)
  end
end"#);
}

#[test]
fn format_stored_into_longer_region_is_rejected() {
    rejects(r#"
main =
  region long
    mut o := (new node)
    region short
      o.name = (format "{}" 1)
    end
  end
end"#);
}

#[test]
fn format_via_callee_stored_into_caller_outer_field_is_rejected() {
    rejects(r#"
--@ node void
set-name o =
  o.name = (format "{}" 7)
end

main =
  region long
    mut o := (new node)
    region short
      (set-name o)
    end
  end
end"#);
}

#[test]
fn format_returned_from_function_stored_into_longer_region_is_rejected() {
    rejects(r#"
--@ []u8
make-bytes =
  (format "{}" 1)
end

main =
  region long
    mut o := (new node)
    region short
      o.name = (make-bytes)
    end
  end
end"#);
}

#[test]
fn format_into_field_in_same_region_is_accepted() {
    accepts(r#"
main =
  region same
    mut o := (new node)
    o.name = (format "{}" 1)
    (println o.name)
  end
end"#);
}


#[test]
fn stack_fresh_constructors_may_be_returned() {
    accepts(r#"
type pair-node =
  a node
  b node
end

--@ pair-node
fresh-pair =
  (pair-node (node "x" .none) (node "y" .none))
end

--@ node
fresh-node =
  (node "x" .none)
end

--@ i32 i32
local-fixed-count n =
  local := [1 2 3]
  local[0]
end
"#);
}

#[test]
fn stack_variable_escapes_are_rejected() {
    rejects(r#"
type pair-node =
  a node
  b node
end

--@ pair-node
bad-var =
  n := (node "x" .none)
  (pair-node n n)
end
"#);
    rejects(r#"
--@ (option node)
bad-option =
  n := (node "x" .none)
  (.some n)
end
"#);
}

#[test]
fn stack_local_slice_view_escapes_are_rejected() {
    rejects(r#"
--@ []i32
bad-view =
  local := [1 2 3]
  local[0:2]
end
"#);
    rejects(r#"
--@ []i32
bad-local =
  local := [1 2 3]
  local
end
"#);
    rejects(r#"
type box =
  items []i32
end

--@ box
bad-box =
  local := [1 2 3]
  mut b := (new box)
  b.items = local[0:2]
  b
end
"#);
    rejects(r#"
type box =
  items []i32
end

--@ box void
bad-param b =
  local := [1 2 3]
  b.items = local[0:2]
end
"#);
}

#[test]
fn fresh_literal_stores_build_in_region_destination() {
    accepts(r#"
type card =
  name []u8
end

--@ card
make-card =
  mut c := (new card)
  c.name = "Hello"
  c
end

--@ i32 []u8
sign-name n =
  if (= n 0)
    "zero"
  else
    "nonzero"
  end
end

main =
  mut l := (new list)
  using l
    l.head = (.some (node "x" .none))
  end
  region outer
    mut o := (new node)
    o.next = (.some (node "x" .none))
  end
  (say "ok")
end
"#);
}

#[test]
fn named_local_is_not_implicitly_stored_into_longer_lived_value() {
    rejects(r#"
main =
  region long
    mut o := (new node)
    s := "tmp"
    o.name = s
  end
end
"#);
    rejects(r#"
main =
  mut l := (new list)
  using l
    mut n := (node "x" .none)
    l.head = (.some n)
  end
  (say "ok")
end
"#);
    rejects(r#"
--@ node
bad =
  n := (node "x" .none)
  n
end
"#);
}

#[test]
fn callee_fresh_literal_store_requires_dynamic_destination() {
    accepts(r#"
type card =
  name []u8
end

--@ card void
set-name c =
  c.name = "fresh"
end

main =
  mut c := (new card)
  (set-name c)
end
"#);
    rejects(r#"
type card =
  name []u8
end

--@ card void
set-name c =
  c.name = "fresh"
end

main =
  c := (card "old")
  (set-name c)
end
"#);
}

#[test]
fn loop_body_bindings_do_not_outlive_iteration() {
    rejects(r#"
main =
  mut o := (new node)
  mut i := 0
  while (< i 2)
    s := "tmp"
    o.name = s
    i = (+ i 1)
  end
end
"#);
    accepts(r#"
main =
  mut i := 0
  while (< i 2)
    o := (node "tmp" .none)
    (say o.name)
    i = (+ i 1)
  end
end
"#);
}

#[test]
fn nested_lifetimes_allow_short_to_point_at_long() {
    accepts(r#"
main =
  region outer
    o := (node "x" .none)
    region inner
      mut h := (new node)
      h.next = (.some o)
    end
  end
end
"#);
    rejects(r#"
main =
  region outer
    mut o := (new node)
    region inner
      n := (node "x" .none)
      o.next = (.some n)
    end
  end
end
"#);
    rejects(r#"
main =
  region outer
    mut o := (new node)
    if true
      n := (node "x" .none)
      o.next = (.some n)
    end
  end
end
"#);
}

#[test]
fn copyable_stack_values_may_return_in_caller_space() {
    accepts(r#"
type pair2 =
  a i32
  b i32
end

--@ [2]i32
copy-fixed =
  xs := [1 2]
  xs
end

--@ pair2
copy-pair =
  p := (pair2 1 2)
  p
end

--@ []u8
fresh =
  "hi"
end
"#);
    rejects(r#"
--@ node
bad =
  n := (node "x" .none)
  n
end
"#);
}

#[test]
fn scalar_only_struct_store_from_callee_stack_is_rejected() {
    rejects(r#"
type point =
  x i32
end

type box =
  p point
end

--@ box void
stash b =
  p := (point 42)
  b.p = p
end

main =
  mut b := (new box)
  (stash b)
end
"#);
    accepts(r#"
type point =
  x i32
end

type box =
  p point
end

--@ box point void
stash b p =
  b.p = p
end

main =
  mut b := (new box)
  p := (new point 42)
  (stash b p)
end
"#);
}

#[test]
fn scalar_only_struct_loop_value_in_outer_struct_is_rejected() {
    rejects(r#"
type point =
  x i32
end

type box =
  p point
end

main =
  mut b := (new box)
  mut i := 0
  while (< i 2)
    p := (point i)
    b.p = p
    i = (+ i 1)
  end
end
"#);
    accepts(r#"
type point =
  x i32
end

type box =
  p point
end

main =
  region same
    mut b := (new box)
    mut i := 0
    while (< i 2)
      p := (new point i)
      b.p = p
      i = (+ i 1)
    end
  end
end
"#);
}

#[test]
fn fixed_array_field_store_requires_outlives() {
    rejects(r#"
type array-box =
  xs [3]i32
end

main =
  mut b := (new array-box)
  region scratch
    local := [1 2 3]
    b.xs = local
  end
end
"#);
    accepts(r#"
type array-box =
  xs [3]i32
end

main =
  mut b := (array-box [0 0 0])
  local := [1 2 3]
  b.xs = local
  (println b.xs[0])
end
"#);
    accepts(r#"
type array-box =
  xs [3]i32
end

main =
  region same
    mut b := (new array-box)
    b.xs = [1 2 3]
  end
end
"#);
}

#[test]
fn scalar_only_struct_option_payload_requires_outlives() {
    rejects(r#"
type point =
  x i32
end

type maybe-box =
  p (option point)
end

main =
  mut b := (new maybe-box)
  region scratch
    p := (point 42)
    b.p = (.some p)
  end
end
"#);
    rejects(r#"
type point =
  x i32
end

type maybe-box =
  p (option point)
end

main =
  region long
    mut b := (new maybe-box)
    region short
      p := (new point 42)
      b.p = (.some p)
    end
  end
end
"#);
    accepts(r#"
type point =
  x i32
end

type maybe-box =
  p (option point)
end

main =
  region same
    mut b := (new maybe-box)
    p := (new point 42)
    b.p = (.some p)
  end
end
"#);
}

#[test]
fn scalar_only_struct_append_requires_outlives() {
    rejects(r#"
type point =
  x i32
end

main =
  region long
    mut xs := (new [..]point 0)
    region short
      p := (point 42)
      (append xs p)
    end
  end
end
"#);
    accepts(r#"
type point =
  x i32
end

main =
  region same
    mut xs := (new [..]point 0)
    p := (new point 42)
    (append xs p)
  end
end
"#);
}

#[test]
fn scalar_only_struct_match_binding_requires_outlives() {
    rejects(r#"
type point =
  x i32
end

type box =
  p point
end

main =
  region long
    mut b := (new box)
    region short
      p := (point 42)
      o := (.some p)
      match o
      .some q
        b.p = q
      .none
        (say "-")
      end
    end
  end
end
"#);
    accepts(r#"
type point =
  x i32
end

type box =
  p point
end

main =
  region same
    mut b := (new box)
    p := (new point 42)
    o := (.some p)
    match o
    .some q
      b.p = q
    .none
      (say "-")
    end
  end
end
"#);
}

#[test]
fn scalar_only_struct_if_branch_requires_outlives() {
    rejects(r#"
type point =
  x i32
end

type box =
  p point
end

main =
  region long
    mut b := (new box)
    region short
      p := (point 42)
      b.p = if true
        p
      else
        (point 0)
      end
    end
  end
end
"#);
    accepts(r#"
type point =
  x i32
end

type box =
  p point
end

main =
  region same
    mut b := (new box)
    p := (new point 42)
    b.p = if true
      p
    else
      (new point 0)
    end
  end
end
"#);
}

#[test]
fn scalar_only_struct_callee_field_store_requires_outlives() {
    rejects(r#"
type point =
  x i32
end

type box =
  p point
end

--@ box void
stash b =
  p := (new point 42)
  b.p = p
end

main =
  mut b := (new box)
  region short
    (stash b)
  end
  (println "{}" b.p.x)
end
"#);
    rejects(r#"
type point =
  x i32
end

type box =
  p point
end

--@ box point void
stash b p =
  b.p = p
end

main =
  mut b := (new box)
  region short
    p := (new point 42)
    (stash b p)
  end
  (println "{}" b.p.x)
end
"#);
    accepts(r#"
type point =
  x i32
end

type box =
  p point
end

--@ box point void
stash b p =
  b.p = p
end

main =
  region same
    mut b := (new box)
    p := (new point 42)
    (stash b p)
    (println "{}" b.p.x)
  end
end
"#);
}

#[test]
fn stack_values_stay_valid_while_in_scope() {
    accepts(r#"
--@ []i32 i32
first xs =
  xs[0]
end

main =
  local := [1 2 3]
  x := (first local)
  (say "ok")
  x
end
"#);
}

#[test]
fn if_keeps_all_possible_regions() {
    rejects(r#"
main =
  region long
    mut o := (new node)
    region short
      o.name = if true
        (new []u8 1)
      else
        o.name
      end
    end
    (println o.name)
  end
end"#);
    accepts(r#"
main =
  region long
    mut o := (new node)
    o.name = if true
      (new []u8 1)
    else
      (new []u8 2)
    end
    (println o.name)
  end
end"#);
}

#[test]
fn match_keeps_all_possible_regions() {
    rejects(r#"
enum pick =
  tmp
  keep
end

main =
  region long
    mut o := (new node)
    region short
      mut s := (new []u8 1)
      c := .tmp
      o.name = match c
        .tmp
          s
        .keep
          o.name
      end
    end
    (println o.name)
  end
end"#);
    accepts(r#"
enum pick =
  tmp
  keep
end

main =
  region long
    mut o := (new node)
    c := .tmp
    o.name = match c
      .tmp
        (new []u8 1)
      .keep
        (new []u8 2)
    end
    (println o.name)
  end
end"#);
}

#[test]
fn or_keeps_all_possible_regions() {
    rejects(r#"
main =
  region long
    mut o := (new node)
    region short
      mut s := (new []u8 1)
      opt := (.some s)
      o.name = opt or o.name
    end
    (println o.name)
  end
end"#);
    accepts(r#"
main =
  region long
    mut o := (new node)
    opt := (.some (new []u8 1))
    o.name = opt or (new []u8 2)
    (println o.name)
  end
end"#);
}

#[test]
fn store_into_multi_region_destination_must_outlive_every_region() {
    rejects(r#"
main =
  region outer
    mut fallback := (new node)
    region inner
      mut x := if true
        (new node)
      else
        fallback
      end
      t := (new node)
      x.next = (.some t)
    end
  end
end"#);
}

#[test]
fn fresh_call_result_bound_in_loop_append_is_rejected() {
    rejects(r#"
type point =
  x i32
  y i32
end

type box2 =
  xs [..]point
end

--@ i32 point
mk i =
  (point i i)
end

main =
  mut b := (new box2)
  mut i := 0
  while (< i 3)
    x := (mk i)
    (append b.xs x)
    i = (+ i 1)
  end
end"#);
}

#[test]
fn fresh_call_result_bound_and_stored_into_param_is_rejected() {
    rejects(r#"
type point =
  x i32
end

type box =
  p point
end

--@ i32 point
mk i =
  (point i)
end

--@ box void
stash b =
  x := (mk 1)
  b.p = x
end"#);
}

#[test]
fn fresh_call_result_store_into_stack_param_is_rejected() {
    rejects(r#"
type point =
  x i32
end

type box =
  p point
end

--@ i32 point
mk i =
  (point i)
end

--@ box void
stash b =
  b.p = (mk 1)
end

main =
  b := (box (point 0))
  (stash b)
end"#);
}

#[test]
fn fresh_call_result_store_into_dynamic_param_is_accepted() {
    accepts(r#"
type point =
  x i32
end

type box =
  p point
end

--@ i32 point
mk i =
  (point i)
end

--@ box void
stash b =
  b.p = (mk 1)
end

main =
  mut b := (new box)
  (stash b)
end"#);
}

#[test]
fn fresh_call_result_store_builds_in_region_destination() {
    accepts(r#"
type point =
  x i32
end

type box =
  p point
end

--@ i32 point
mk i =
  (point i)
end

main =
  region long
    mut b := (new box)
    region short
      b.p = (mk 1)
    end
  end
end"#);
    rejects(r#"
type point =
  x i32
end

type box =
  p point
end

--@ i32 point
mk i =
  (point i)
end

main =
  region long
    mut b := (new box)
    region short
      x := (mk 1)
      b.p = x
    end
  end
end"#);
}

#[test]
fn nested_wrapper_preserves_fresh_call_result() {
    accepts(r#"
type point =
  x i32
end

type box =
  p point
end

--@ i32 point
mk i =
  (point i)
end

--@ i32 point
wrap i =
  (mk i)
end

main =
  region long
    mut b := (new box)
    region short
      b.p = (wrap 1)
    end
  end
end"#);
    rejects(r#"
type point =
  x i32
end

type box =
  p point
end

--@ i32 point
mk i =
  (point i)
end

--@ i32 point
wrap i =
  (mk i)
end

main =
  region long
    mut b := (new box)
    region short
      x := (wrap 1)
      b.p = x
    end
  end
end"#);
}

#[test]
fn new_call_result_stays_region_value() {
    rejects(r#"
type point =
  x i32
end

type box =
  p point
end

--@ point
mk-new =
  (new point 1)
end

main =
  region long
    mut b := (new box)
    region short
      b.p = (mk-new)
    end
  end
end"#);
    accepts(r#"
type point =
  x i32
end

type box =
  p point
end

--@ point
mk-new =
  (new point 1)
end

main =
  region same
    mut b := (new box)
    b.p = (mk-new)
  end
end"#);
}

#[test]
fn mixed_fresh_and_region_return_applies_both_rules() {
    rejects(r#"
type point =
  x i32
end

type box =
  p point
end

--@ i32 point
mk-mixed i =
  if true
    (point i)
  else
    mut p := (new point i)
    p
  end
end

main =
  region long
    mut b := (new box)
    region short
      b.p = (mk-mixed 1)
    end
  end
end"#);
    rejects(r#"
type point =
  x i32
end

type box =
  p point
end

--@ i32 point
mk-mixed i =
  if true
    (point i)
  else
    mut p := (new point i)
    p
  end
end

--@ box void
stash b =
  b.p = (mk-mixed 1)
end

main =
  b := (box (point 0))
  (stash b)
end"#);
    accepts(r#"
type point =
  x i32
end

type box =
  p point
end

--@ i32 point
mk-mixed i =
  if true
    (point i)
  else
    mut p := (new point i)
    p
  end
end

main =
  region same
    mut b := (new box)
    b.p = (mk-mixed 1)
  end
end"#);
    accepts(r#"
type point =
  x i32
end

type box =
  p point
end

--@ i32 point
mk-mixed i =
  if true
    (point i)
  else
    mut p := (new point i)
    p
  end
end

--@ box void
stash b =
  b.p = (mk-mixed 1)
end

main =
  mut b := (new box)
  (stash b)
end"#);
}

#[test]
fn fresh_call_result_propagated_with_or_fail_is_accepted() {
    accepts(r#"
union app-error =
  missing i32
  invalid i32
end

--@ []u8 (result i32 app-error)
read-length bytes =
  if (= (len bytes) 0)
    (.err (.invalid 0))
  else
    (.ok (as i32 (len bytes)))
  end
end

--@ []u8 (result i32 app-error)
length-plus-one bytes =
  n := (read-length bytes) or fail
  (.ok (+ n 1))
end"#);
}

#[test]
fn matched_fresh_call_result_returned_from_callee() {
    accepts(r#"
enum fs-error =
  read-failed
  write-failed
end

--@ i32 (result []u8 fs-error)
read-all-fd fd =
  mut out := (new [..]u8 0)
  if (= fd 0)
    .err .read-failed
  else
    .ok out
  end
end

--@ i32 (result []u8 fs-error)
read-file fd =
  result := (read-all-fd fd)
  match result
  .ok bytes
    (.ok bytes)
  .err e
    (.err e)
  end
end

--@ i32 (result u64 fs-error)
write-all-fd fd =
  mut offset := 0
  if (= fd 0)
    .err .write-failed
  else
    .ok offset
  end
end

--@ i32 (result u64 fs-error)
write-file fd =
  result := (write-all-fd fd)
  match result
  .ok written
    (.ok written)
  .err e
    (.err e)
  end
end"#);
}
