use monk::{check, load_file, parse};

fn check_src(src: &str) -> Vec<String> {
    let src = format!("--@ []u8 void\nsay bytes =\nend\n{src}");
    let program = parse(&src).unwrap();
    check(&program)
        .into_iter()
        .map(|error| error.message)
        .collect()
}

fn assert_ok(src: &str) {
    let errors = check_src(src);
    assert!(errors.is_empty(), "expected no errors, got {errors:?}");
}

fn assert_err(src: &str, needle: &str) {
    let errors = check_src(src);
    assert!(
        errors.iter().any(|error| error.contains(needle)),
        "expected an error containing {needle:?}, got {errors:?}"
    );
}

#[test]
fn checks_types_products_and_generics() {
    assert_ok(
        r#"
type point =
    x i32
    y i32
end

type (pair a b) =
    first a
    second b
end

--@ i32 i32 (pair i32 i32)
pair-new a b =
    (pair a b)
end

--@ (pair i32 i32) i32
pair-first p =
    p.first
end

--@ i32 i32 point
point-new x y =
    (point x y)
end
"#,
    );
}

#[test]
fn checks_unions_enums_and_matches() {
    assert_ok(
        r#"
type circle =
    radius i32
end

type rect =
    width i32
    height i32
end

union shape =
    circle circle
    rect rect
end

enum color =
    red
    green
    blue
end

--@ color i32
color-code c =
    match c
    .red
        1
    .green
        2
    .blue
        3
    end
end

--@ shape i32
shape-code s =
    match s
    .circle c
        c.radius
    .rect r
        r.width
    end
end
"#,
    );
}

#[test]
fn rejects_non_exhaustive_matches() {
    assert_err(
        r#"
enum color =
    red
    green
    blue
end

--@ color i32
code c =
    match c
    .red
        1
    .green
        2
    end
end
"#,
        ".blue",
    );
}

#[test]
fn rejects_missing_nested_pattern() {
    assert_err(
        r#"
enum punctuation =
    lbrace
    rbrace
end

union token =
    word []u8
    punct punctuation
end

--@ token i32
code tok =
    match tok
    .word
        1
    .punct .lbrace
        2
    end
end
"#,
        "is missing .rbrace",
    );
}

#[test]
fn checks_patterns_with_wildcards_and_nesting() {
    assert_ok(
        r#"
enum color =
    red
    green
    blue
end

union inner =
    ok i32
    none
end

union outer =
    wrapped inner
    plain i32
end

--@ color i32
color-rank c =
    match c
    .red
        1
    _
        0
    end
end

--@ outer i32
nested-pattern o =
    match o
    .wrapped .ok value
        value
    .wrapped .none
        0
    .plain _
        0
    end
end

--@ outer i32
wildcard-pattern o =
    match o
    .wrapped .ok _
        1
    _
        0
    end
end

--@ (option outer) i32
wildcard-only o =
    match o
    _ 0
    end
end
"#,
    );
}

#[test]
fn checks_option_and_result() {
    assert_ok(
        r#"
union load-error =
    io i32
    parse bool
end

--@ (option i32) i32
or-zero o =
    o or 0
end

--@ (result i32 load-error) (result i32 load-error)
propagate r =
    x := r or fail
    .ok x
end
"#,
    );
    assert_err(
        r#"
union load-error =
    io i32
end

--@ (result i32 load-error) i32
bad r =
    r or 0
end
"#,
        "no `or <expr>` form",
    );
}

#[test]
fn checks_builtins_and_operators() {
    assert_ok(
        r#"
--@ u8 []u8 u8
pick byte bytes =
    mut i := 0
    mut found := 0
    while (and (not (= i (len bytes))) (< i (len bytes)))
        if (= bytes[i] byte)
            found = bytes[i]
            i = (len bytes)
        else
            i = (+ i 1)
        end
    end
    bytes[0:1][0]
end

--@ i32 i32 i32 i32
sum-three a b c =
    (+ a b c)
end

--@ i32 i32 i32 bool
in-order a b c =
    (< a b c)
end
"#,
    );
    assert_err(
        r#"
--@ i32 []u8 i32
bad n bytes =
    (+ n (len n))
end
"#,
        "`len` needs a slice",
    );
}

#[test]
fn checks_new_and_owning_forms() {
    assert_ok(
        r#"
type (owning box) =
    items []i32
end

--@ i32 box
make-box count =
    mut b := (new box)
    using b
        b.items = (new []i32 count)
    end
    b
end

--@ box box
clone-box b =
    (clone b main)
end

--@ box box
move-box (consume b) =
    (transmute b main)
end

--@ box void
release-box (consume b) =
    (invalidate b)
end

--@ i32 box
escape-box count =
    subregion scratch
        b := (make-box count)
        (escape/deep b)
    end
end
"#,
    );
}

#[test]
fn checks_blank_allocations() {
    assert_ok(
        r#"
type point =
    x i32
    y i32
end

type box =
    count i32
    items []u8
    maybe (option point)
end

type (owning own-box) =
    items []point
end

enum color =
    red
    green
end

union shape =
    circle point
    raw []u8
end

type node =
    value i32
    next (option node)
end

union chain =
    stop
    link chain
end

--@ box
blank-box =
    (new box)
end

--@ box u64
box-items-len b =
    (len b.items)
end

--@ (option point)
blank-option =
    (new (option point))
end

--@ (result point i32)
blank-result =
    (new (result point i32))
end

--@ i32
blank-result-sum =
    r := (new (result point i32))
    match r
    .ok p
        (+ p.x p.y)
    .err e
        e
    end
end

--@ shape
blank-shape =
    (new shape)
end

--@ shape u64
blank-shape-sum s =
    match s
    .circle p
        (as u64 (+ p.x p.y))
    .raw bytes
        (len bytes)
    end
end

--@ color
blank-color =
    (new color)
end

--@ color i32
blank-color-code c =
    match c
    .red
        1
    .green
        2
    end
end

--@ own-box
blank-own-box =
    (new own-box)
end

--@ u64
blank-own-box-len =
    b := (new own-box)
    (len b.items)
end

--@ node
blank-node =
    (new node)
end

--@ node i32
blank-node-next-none n =
    match n.next
    .none
        1
    .some x
        0
    end
end

--@ chain
blank-chain =
    (new chain)
end

--@ []u8
blank-slice =
    (new []u8)
end

--@ [][]u8
blank-nested-slice =
    (new [][]u8)
end

--@ i32 []point
blank-points n =
    (new []point n)
end

--@ i32 []box
blank-boxes n =
    (new []box n)
end

--@ (t type)
blank-generic t =
    (new t)
end

--@ point
generic-point =
    (blank-generic point)
end

--@ i32
generic-point-sum =
    p := (blank-generic point)
    (+ p.x p.y)
end
"#,
    );
}

#[test]
fn checks_slice_allocations() {
    assert_ok(
        r#"
type point =
    x i32
    y i32
end

type (owning box) =
    items []i32
end

type (pair a b) =
    first a
    second b
end

--@ []u8
empty-bytes =
    (new []u8)
end

--@ i32 []u8
counted-bytes count =
    (new []u8 count)
end

--@ []u8
literal-bytes =
    (new []u8 ['m' 'o' 'n' 'k'])
end

--@ []i32
literal-ints =
    (new []i32 [1 2 3])
end

--@ point []point
literal-points p =
    (new []point [p])
end

--@ i32 []point
counted-points count =
    (new []point count)
end

--@ i32 [][]u8
nested-slices count =
    (new [][]u8 count)
end

--@ (b type) (value b)
pair-of b value =
    (pair value value)
end

--@ []u8 (pair []u8 []u8)
pair-bytes bytes =
    (pair-of []u8 bytes)
end

--@ box []box
literal-boxes box =
    (new []box [box])
end
"#,
    );
    assert_ok(
        r#"
type point =
    x i32
    y i32
end

--@ point
partial-point =
    (new point 4)
end
"#,
    );
    assert_err(
        r#"
bad =
    (new []i32 ["no"])
end
"#,
        "expected i32",
    );
    assert_ok(
        r#"
ints = [1 2 3]
bytes = ['a' 'b']
"#,
    );
    assert_err(
        r#"
bad = [1 true]
"#,
        "slice elements must have the same type",
    );
    assert_err(
        r#"
bad =
    []u8
end
"#,
        "a type is not a value",
    );
    assert_err(
        r#"
bad =
    (new []u8 1 2)
end
"#,
        "`new` slice initializer takes one size or list, not 2 values",
    );
}

#[test]
fn checks_new_named_positional_and_scalar_forms() {
    assert_ok(
        r#"
type student =
    name []u8
    age u8
end

--@ student
named =
    (new student (.name "Salty" .age 25))
end

--@ student
named-partial =
    (new student (.age 25))
end

--@ u8 []u8 student
by-field-name age name =
    (new student age name)
end

--@ student
by-declaration-order =
    (new student "Salty" 25)
end

--@ []u8
string-slice =
    (new []u8 "Alpha")
end

--@ u8 u8
implicit-binding age =
    s = (new student (.age age))
    s.age
end
"#,
    );
    assert_err(
        r#"
type student =
    name []u8
    age u8
end

bad =
    (new student 1 (.name "x"))
end
"#,
        "named fields cannot be mixed",
    );
    assert_err(
        r#"
type student =
    name []u8
    age u8
end

bad =
    (new student (.missing 1))
end
"#,
        "has no field `missing`",
    );
    assert_err(
        r#"
bad =
    x = 1
    x = 2
    x
end
"#,
        "immutable binding",
    );
}

#[test]
fn checks_option_sugar_and_using_scope() {
    assert_ok(
        r#"
type point =
    x i32
    y i32
end

type maybe-point =
    value (option point)
end

type (owning box) =
    items []i32
end

type holder =
    b (option box)
end

--@ i32 (option point)
make-option x =
    (point x 2)
end

--@ (option point) i32
option-x p =
    match p
    .some x
        x.x
    .none
        0
    end
end

--@ i32 maybe-point
fill-option x =
    mut m := (new maybe-point)
    m.value = (new point x 4)
    m
end

--@ maybe-point i32
read-option m =
    match m.value
    .some p
        p.x
    .none
        0
    end
end

--@ (option i32) i32
pattern-binding-assignment o =
    match o
    .some x
        x = 7
        x
    .none
        0
    end
end

--@ i32 void
invalidate-field count =
    mut h := (new holder)
    h.b = (new box)
    (invalidate h.b)
end

--@ i32 i32
using-is-not-a-scope count =
    mut b := (new box)
    using b
        items := (new []i32 count)
        b.items = items
        answer := count
    end
    answer
end

--@ i32 []u8
escape-slice-bytes count =
    subregion scratch
        bytes := (new []u8 count)
        (escape bytes)
    end
end
"#,
    );
    assert_err(
        r#"
type point =
    x i32
end

--@ (option point) i32
bad p =
    p.missing
end
"#,
        "cannot access field `missing` on union (option point)",
    );
    assert_err(
        r#"
type point =
    x i32
end

--@ (option point) i32
bad p =
    p.x
end
"#,
        "cannot access field `x` on union (option point)",
    );
    assert_err(
        r#"
type point =
    x i32
end

type maybe-point =
    value (option point)
end

--@ maybe-point void
bad m =
    m.value.x = 1
end
"#,
        "cannot access field `x` on union (option point)",
    );
    assert_err(
        r#"
--@ []u8 void
bad bytes =
    (puts bytes)
end
"#,
        "unknown function `puts`",
    );
}

#[test]
fn rejects_invented_forms() {
    assert_err(
        r#"
bad x =
    (new/mut x)
end
"#,
        "unknown function `new/mut`",
    );
    assert_err(
        r#"
bad d s =
    (copy-bytes d s)
end
"#,
        "unknown function `copy-bytes`",
    );
    assert_err(
        r#"
bad s i =
    (at s i)
end
"#,
        "unknown function `at`",
    );
    assert_err(
        r#"
bad s =
    (slice s 0 1)
end
"#,
        "unknown function `slice`",
    );
    assert_err(
        r#"
--@ (option i32) i32
bad o =
    o or fail
end
"#,
        "`or fail` needs a result",
    );
}

#[test]
fn rejects_buffer_as_builtin_type() {
    assert_err(
        r#"
--@ i32 (buffer u8)
bad b =
    b
end
"#,
        "unknown type `buffer`",
    );
    assert_err(
        r#"
--@ []u8 string
bad s =
    s
end
"#,
        "unknown type `string`",
    );
}

#[test]
fn rejects_immutable_assignment() {
    assert_err(
        r#"
--@ i32 i32
bad x =
    mut i := x
    i = 2
    y := i
    y = i
    x
end
"#,
        "immutable",
    );
}

#[test]
fn rejects_copy_of_owning_value() {
    assert_err(
        r#"
type (owning box) =
    items []i32
end

--@ box box
bad b =
    (copy b main)
end
"#,
        "use `clone`",
    );
}

#[test]
fn rejects_copy_of_handle_bearing_value() {
    assert_err(
        r#"
type view =
    items []i32
end

--@ view view
bad v =
    (copy v main)
end
"#,
        "use `clone`",
    );
}

#[test]
fn rejects_invalidate_of_borrowed_value() {
    assert_err(
        r#"
type (owning box) =
    items []i32
end

--@ box void
bad b =
    (invalidate b)
end
"#,
        "creator rights",
    );
}

#[test]
fn rejects_invalidate_of_aliased_value() {
    assert_err(
        r#"
bad =
    s := (new []i32 4)
    alias := s
    (invalidate s)
end
"#,
        "aliased",
    );
}

#[test]
fn rejects_struct_field_aliases_for_uniqueness() {
    assert_err(
        r#"
type (owning box) =
    items []i32
end

type holder =
    items []i32
end

bad =
    s := (new []i32 4)
    h := (holder s)
    (invalidate s)
end
"#,
        "aliased",
    );
    assert_err(
        r#"
type (owning box) =
    items []i32
end

type diag =
    b box
end

bad =
    b := (new box)
    d := (diag b)
    (transmute b main)
end
"#,
        "aliased",
    );
    assert_err(
        r#"
type (owning box) =
    items []i32
end

union maybe =
    present box
end

bad =
    b := (new box)
    m := (.present b)
    (invalidate b)
end
"#,
        "aliased",
    );
}

#[test]
fn rejects_use_after_invalidate() {
    assert_err(
        r#"
--@ []u8 void
bad (consume s) =
    (invalidate s)
    (len s)
end
"#,
        "already been moved",
    );
}

#[test]
fn rejects_consume_parameter_left_alive() {
    assert_err(
        r#"
type (owning box) =
    items []i32
end

--@ box void
bad (consume b) =
    b
end
"#,
        "consume parameter",
    );
}

#[test]
fn rejects_escape_outside_subregion() {
    assert_err(
        r#"
type (owning box) =
    items []i32
end

--@ box box
bad b =
    (escape b)
end
"#,
        "only legal inside a subregion",
    );
}

#[test]
fn rejects_second_escape_in_subregion() {
    assert_err(
        r#"
type (owning box) =
    items []i32
end

--@ i32 box
bad count =
    subregion scratch
        mut b := (new box)
        b.items = (new []i32 count)
        (escape b)
        (escape b)
    end
end
"#,
        "only once",
    );
}

#[test]
fn checks_escape_origin() {
    assert_ok(
        r#"
type (owning box) =
    items []i32
end

--@ i32 box
escape-box count =
    subregion scratch
        mut b := (new box)
        using b
            b.items = (new []i32 count)
        end
        (escape/deep b)
    end
end
"#,
    );
    assert_ok(
        r#"
type (owning box) =
    items []i32
end

--@ box box
escape-outer (consume b) =
    subregion scratch
        (escape/deep b)
    end
end
"#,
    );
}

#[test]
fn rejects_using_a_type_name() {
    assert_err(
        r#"
type (owning box) =
    items []i32
end

--@ i32 void
bad count =
    using box
        x := (new []i32 count)
    end
end
"#,
        "using",
    );
}

#[test]
fn rejects_unknown_region_destination() {
    assert_err(
        r#"
type point =
    x i32
    y i32
end

--@ point point
bad p =
    (copy p nowhere)
end
"#,
        "unknown region",
    );
}

#[test]
fn checks_closures_and_function_handles() {
    assert_ok(
        r#"
type i32-handler =
    fn i32 i32
end

--@ i32 i32
double x =
    (* x 2)
end

--@ i32-handler i32 i32
apply-twice f x =
    (f (f x))
end

--@ i32 i32
scale-four x =
    (apply-twice double x)
end

--@ i32 i32
scale-twice x =
    factor := 2
    scale := (fn y = (* y factor) end)
    (scale (scale x))
end
"#,
    );
}

#[test]
fn checks_function_handle_restrictions() {
    assert_ok(
        r#"
type i32-handler =
    fn i32 i32
end

--@ i32-handler
double-handler =
    (fn x = (* x 2) end)
end

type view =
    items []u8
end

type write-handler =
    fn []u8 []u8 void
end

--@ []u8 []u8 void
write-bytes out bytes =
    mut i := 0
    while (< i (len bytes))
        out[i] = bytes[i]
        i = (+ i 1)
    end
end

--@ write-handler []u8 void
greet handler out =
    (handler out "hello")
end

--@ view []u8 void
fill v bytes =
    v.items = bytes
end

--@ view []u8 void
fill-alias v bytes =
    alias := bytes
    v.items = alias
end
"#,
    );
    assert_err(
        r#"
type i32-handler =
    fn i32 i32
end

--@ i32-handler i32 i32
apply f x =
    (f x)
end

--@ i32 i32
bad-handle x =
    factor := 2
    (apply (fn y = (* y factor) end) x)
end
"#,
        "capturing closure cannot be stored in a typed function handle",
    );
    assert_err(
        r#"
--@ i32 i32
bad-return x =
    (fn y = (+ x y) end)
end
"#,
        "capturing closure cannot outlive the scope that created it",
    );
    assert_err(
        r#"
type view =
    items []u8
end

type writer =
    fn view []u8 void
end

--@ view []u8 void
bad-writer v bytes =
    v.items = bytes
end

--@ writer view []u8 void
call-writer w v bytes =
    (w v bytes)
end

--@ view []u8 void
bad v bytes =
    (call-writer bad-writer v bytes)
end
"#,
        "cannot be used as a typed function handle",
    );
    assert_err(
        r#"
type view =
    items []u8
end

type writer =
    fn view []u8 void
end

--@ view []u8 void
bad-writer v bytes =
    alias := bytes
    v.items = alias
end

--@ writer view []u8 void
call-writer w v bytes =
    (w v bytes)
end

--@ view []u8 void
bad v bytes =
    (call-writer bad-writer v bytes)
end
"#,
        "cannot be used as a typed function handle",
    );
}

#[test]
fn checks_generic_function_type_arguments() {
    assert_ok(
        r#"
type (pair a b) =
    first a
    second b
end

--@ (b type) (value b)
wrap b value =
    (pair value value)
end

--@ i32 (pair i32 i32)
wrapped x =
    (wrap i32 x)
end
"#,
    );
}

#[test]
fn checks_multiline_call_with_variant_argument() {
    assert_ok(
        r#"
enum kind =
    alpha
    beta
end

type record =
    kind kind
    count i32
end

--@ record
make =
    (record .alpha 0)
end
"#,
    );
}

#[test]
fn widens_integer_comparisons() {
    assert_ok(
        r#"
--@ u8 i32 bool
below-limit byte limit =
    (< byte limit)
end

--@ u8 i32 bool
matches-limit byte limit =
    (= byte limit)
end

--@ u16 i64 bool
same-wide word value =
    (<= word value)
end
"#,
    );
    assert_err(
        r#"
--@ u8 i8 bool
bad a b =
    (< a b)
end
"#,
        "comparable width",
    );
}

#[test]
fn allows_reusing_region_name_after_scope_closes() {
    assert_ok(
        r#"
ok =
    region scratch
        x := 1
    end
    region outer
        region scratch
            y := 2
        end
    end
end
"#,
    );
}

#[test]
fn rejects_nested_duplicate_region() {
    assert_err(
        r#"
bad =
    region dup
        region dup
            1
        end
    end
end
"#,
        "conflicting region",
    );
    assert_err(
        r#"
bad =
    region main
        1
    end
end
"#,
        "conflicting region",
    );
}

#[test]
fn rejects_out_of_scope_region_destination() {
    assert_err(
        r#"
type point =
    x i32
    y i32
end

--@ point point
bad p =
    region local
        x := 1
    end
    (copy p local)
end
"#,
        "not in scope here",
    );
}

#[test]
fn checks_copy_handle_lifetime() {
    assert_ok(
        r#"
type view =
    items []i32
end

--@ i32 void
copy-inside count =
    region outer
        v := (view (new []i32 count))
        subregion inner
            mut w := (copy v inner)
            w.items[0] = 0
        end
    end
end
"#,
    );
    assert_err(
        r#"
type view =
    items []i32
end

--@ i32 void
copy-out count =
    subregion inner
        v := (view (new []i32 count))
        w := (copy v main)
    end
end
"#,
        "outlives destination",
    );
}

#[test]
fn rejects_unescaped_subregion_result() {
    assert_err(
        r#"
type (owning box) =
    items []i32
end

--@ i32 box
bad count =
    subregion scratch
        b := (new box)
        b
    end
end
"#,
        "does not outlive it",
    );
}

#[test]
fn rejects_returning_value_created_in_region() {
    assert_err(
        r#"
--@ i32
bad =
    mut out := 0
    region local
        out = 1
    end
    out
end
"#,
        "cannot return a value created in region",
    );
}

#[test]
fn checks_consume_on_all_paths() {
    assert_ok(
        r#"
type (owning box) =
    items []i32
end

--@ bool box void
release-if flag (consume b) =
    if flag
        (invalidate b)
    else
        (invalidate b)
    end
end

type err =
    code i32
end

--@ box (result i32 err) (result i32 err)
propagate (consume b) r =
    (invalidate b)
    x := r or fail
    (.ok x)
end
"#,
    );
    assert_err(
        r#"
type (owning box) =
    items []i32
end

--@ bool box void
bad flag (consume b) =
    if flag
        (invalidate b)
    else
    end
end
"#,
        "consume parameter",
    );
    assert_err(
        r#"
type (owning box) =
    items []i32
end

type err =
    code i32
end

--@ box (result i32 err) (result i32 err)
bad (consume b) r =
    x := r or fail
    (invalidate b)
    (.ok x)
end
"#,
        "consume parameter",
    );
}

#[test]
fn checks_using_region_requirements() {
    assert_ok(
        r#"
--@ i32 []u8
alloc-in-scratch count =
    using scratch
        (new []u8 count)
    end
end

--@ i32 []u8
forward count =
    (alloc-in-scratch count)
end

main =
    region scratch
        mut bytes := (forward 4)
        bytes[0] = 'b'
    end
end
"#,
    );
    assert_err(
        r#"
--@ i32 []u8
alloc-in-scratch count =
    using scratch
        (new []u8 count)
    end
end

main =
    (alloc-in-scratch 4)
end
"#,
        "requires region",
    );
    assert_err(
        r#"
--@ i32 void
conflict count =
    using scratch
        (new []u8 count)
    end
    region scratch
        x := 1
    end
end
"#,
        "conflicting region",
    );
}

#[test]
fn checks_storage_selection_for_using() {
    assert_ok(
        r#"
type (owning box) =
    items []i32
end

--@ i32 box
reset count =
    subregion scratch
        mut b := (new box)
        using b
            b.items = (new []i32 count)
        end
        (escape/deep b)
    end
end
"#,
    );
}

#[test]
fn checks_escape_handle_provenance() {
    assert_ok(
        r#"
type (owning box) =
    items []i32
end

--@ i32 []i32 box
borrow count items =
    subregion scratch
        mut b := (new box)
        b.items = items
        (escape/deep b)
    end
end

--@ i32 box
own-storage count =
    subregion scratch
        mut b := (new box)
        using b
            b.items = (new []i32 count)
        end
        (escape/deep b)
    end
end
"#,
    );
    assert_err(
        r#"
type (owning box) =
    items []i32
end

--@ i32 box
bad count =
    subregion scratch
        mut b := (new box)
        b.items = (new []i32 count)
        (escape b)
    end
end
"#,
        "value is not flat. use escape/deep",
    );
}

#[test]
fn infers_unannotated_functions_and_returns() {
    assert_ok(
        r#"
type point =
    x i32
    y i32
end

type (pair a b) =
    first a
    second b
end

id x =
    x
end

swap p =
    (pair p.second p.first)
end

make-point x y =
    (point x y)
end

point-x p =
    p.x
end

pair-sum p =
    (+ p.first p.second)
end

use-id = (pair (id 1) (id "hi"))

count-down n =
    if (= n 0)
        0
    else
        (+ 1 (count-down (- n 1)))
    end
end

poly-local =
    f := (fn x = x end)
    (pair (f 1) (f "hi"))
end
"#,
    );
}

#[test]
fn infers_variant_and_match_types() {
    assert_ok(
        r#"
union wrap =
    wrap-value i32
end

make-wrap x =
    .wrap-value x
end

match-wrap v =
    match v
    .wrap-value x
        x
    end
end

nested-match v =
    match v
    .some .ok x
        x
    .some .err e
        0
    .none
        0
    end
end

--@ wrap i32
read-wrap v =
    match v
    .wrap-value x
        x
    end
end
"#,
    );
    assert_err(
        r#"
type first =
    x i32
end

type second =
    x i32
end

read p =
    p.x
end
"#,
        "field `x` is ambiguous; annotate the value",
    );
    assert_ok(
        r#"
type first =
    x i32
end

type second =
    x i32
end

read-first p =
    --@ first
    q := p
    q.x
end
"#,
    );
    assert_err(
        r#"
union first =
    same i32
end

union second =
    same i32
end

make =
    .same 1
end
"#,
        "variant `.same` is ambiguous; annotate the value",
    );
    assert_ok(
        r#"
union first =
    same i32
end

union second =
    same i32
end

make-first =
    --@ first
    x := .same 1
    x
end
"#,
    );
    assert_err(
        r#"
union first =
    same i32
end

union second =
    same i32
end

read v =
    match v
    .same x
        x
    end
end
"#,
        "match value type is ambiguous; annotate the value",
    );
}

#[test]
fn infers_or_fail_result_returns() {
    assert_ok(
        r#"
type err =
    code i32
end

use-fail r =
    x := r or fail
    (.ok x)
end

add-one-result r =
    x := (use-fail r) or fail
    (.ok (+ x 1))
end

type err-a =
    code i32
end

type err-b =
    code i32
end

union all-err =
    a err-a
    b err-b
end

--@ (result i32 err-a) (result i32 err-b) (result i32 all-err)
combine r1 r2 =
    x := r1 or fail
    y := r2 or fail
    (.ok (+ x y))
end
"#,
    );
    assert_err(
        r#"
type err-a =
    code i32
end

type err-b =
    code i32
end

--@ (r1 (result i32 err-a)) (r2 (result i32 err-b))
bad r1 r2 =
    x := r1 or fail
    y := r2 or fail
    (.ok (+ x y))
end
"#,
        "error type err-b is not part of err-a",
    );
}

#[test]
fn checks_or_fail_error_payload_lifetime() {
    assert_ok(
        r#"
type err =
    code i32
end

--@ (result i32 err) (result i32 err)
propagate r =
    x := r or fail
    (.ok x)
end

--@ (result i32 i32) (result i32 i32)
scalar-error-in-region r =
    mut out := 0
    region local
        x := r or fail
        out = x
    end
    (.ok out)
end

--@ (result i32 err)
root-error =
    e := (new err)
    r := (.err e)
    x := r or fail
    (.ok x)
end
"#,
    );
    assert_err(
        r#"
type err =
    code i32
end

--@ (result i32 err)
bad =
    region local
        mut e := (new err)
        e.code = 1
        r := (.err e)
        x := r or fail
        (.ok x)
    end
end
"#,
        "does not outlive the function",
    );
    assert_err(
        r#"
type err =
    code i32
end

--@ (result i32 err)
bad =
    mut out := 0
    subregion scratch
        mut e := (new err)
        e.code = 1
        r := (.err e)
        x := r or fail
        out = x
    end
    (.ok out)
end
"#,
        "does not outlive the function",
    );
    assert_err(
        r#"
type err =
    code i32
end

type (owning box) =
    items []u8
end

--@ (result i32 err)
bad =
    mut out := 0
    region local
        mut b := (new box)
        using b
            mut e := (new err)
            e.code = 1
            r := (.err e)
            x := r or fail
            out = x
        end
    end
    (.ok out)
end
"#,
        "does not outlive the function",
    );
}

#[test]
fn checks_inference_annotation_errors() {
    assert_err(
        r#"
f =
    --@ i32
    x := "hi"
    x
end
"#,
        "expected i32, found []u8",
    );
    assert_err(
        r#"
g =
    --@ i32
    1
end
"#,
        "annotations apply only to bindings",
    );
    assert_err(
        r#"
mono =
    mut f := (fn x = x end)
    y := (f 1)
    z := (f "hi")
    y
end
"#,
        "expected integer literal, found []u8",
    );
}

#[test]
fn rejects_duplicate_parameters() {
    assert_err(
        r#"
f x x =
    x
end
"#,
        "duplicate parameter `x`",
    );
    assert_err(
        r#"
f (consume x) (consume x) =
    (invalidate x)
end
"#,
        "duplicate parameter `x`",
    );
}

#[test]
fn checks_consume_binding_boundaries() {
    assert_ok(
        r#"
type (owning box) =
    items []i32
end

--@ box void
release (consume b) =
    (invalidate b)
end

ok =
    (release (new box))
end
"#,
    );
    assert_err(
        r#"
type (owning box) =
    items []i32
end

--@ box void
release (consume b) =
    (invalidate b)
end

top = (new box)

bad =
    (release top)
end
"#,
        "`consume` needs a local binding; `top` is not one",
    );
    assert_err(
        r#"
type (owning box) =
    items []i32
end

type holder =
    b box
end

--@ box void
release (consume b) =
    (invalidate b)
end

bad =
    h := (holder (new box))
    (release h.b)
end
"#,
        "`consume` needs a whole local binding",
    );
    assert_err(
        r#"
type (owning box) =
    items []i32
end

--@ box void
release (consume b) =
    (invalidate b)
end

bad =
    b := (new box)
    alias := b
    (release b)
end
"#,
        "cannot consume aliased binding `b`",
    );
}

#[test]
fn rejects_aliases_through_fields() {
    assert_err(
        r#"
type (owning box) =
    items []i32
end

type holder =
    b box
end

bad =
    g := (holder (new box))
    x := g.b
    (invalidate g)
end
"#,
        "`g` is aliased",
    );
    assert_err(
        r#"
type (owning box) =
    items []i32
end

type holder =
    b box
end

bad =
    g := (holder (new box))
    mut h := (holder (new box))
    h.b = g.b
    (invalidate g)
end
"#,
        "`g` is aliased",
    );
}

#[test]
fn checks_primitive_casts() {
    assert_ok(
        r#"
--@ f32 i32
to-int x =
    (as i32 x)
end

--@ i32 f32
to-float x =
    (as f32 x)
end

--@ f64 f32
narrow x =
    (as f32 x)
end

--@ u8 i64
widen x =
    (as i64 x)
end

--@ bool i32
flag x =
    (as i32 x)
end

--@ i32 bool
truth x =
    (as bool x)
end

--@ i32 i32
same x =
    (as i32 x)
end

--@ f32
from-literal =
    (as f32 1.5)
end
"#,
    );
    assert_err(
        r#"
type point =
    x i32
end

--@ point i32
bad p =
    (as i32 p)
end
"#,
        "`as` needs a primitive scalar value, found point",
    );
    assert_err(
        r#"
type point =
    x i32
end

--@ i32 point
bad x =
    (as point x)
end
"#,
        "`as` target must be a primitive scalar type, found point",
    );
    assert_err(
        r#"
--@ []u8 i32
bad s =
    (as i32 s)
end
"#,
        "`as` needs a primitive scalar value, found []u8",
    );
    assert_err(
        r#"
--@ i32 (option i32)
bad x =
    (as (option i32) x)
end
"#,
        "`as` target must be a primitive scalar type, found (option i32)",
    );
    assert_err(
        r#"
--@ i32 i32
bad x =
    (as i32)
end
"#,
        "`as` takes a type and a value",
    );
    assert_err(
        r#"
--@ (t type) (x t)
bad t x =
    (as i32 x)
end
"#,
        "add an annotation",
    );
    assert_err(
        r#"
bad x =
    (as i32 x)
end
"#,
        "add an annotation",
    );
}

#[test]
fn rejects_unresolved_types_after_inference() {
    assert_err(
        r#"
io = import "io"
x = (io.write 1 "hi")
"#,
        "add an annotation",
    );
    assert_err(
        r#"
io = import "io"
--@ i32
x = (io.write 1 "hi")
"#,
        "add an annotation",
    );
    assert_err(
        r#"
io = import "io"
x = (io.write 1 "hi")
"#,
        "module loading is not implemented",
    );
    assert_err(
        r#"
io = import "io"
f =
    g := (io.write 1 "hi")
    1
end
"#,
        "unknown type for binding `g`",
    );
    assert_err(
        r#"
f =
    mut x := (fn y = y end)
    0
end
"#,
        "unknown type for binding `x`",
    );
    assert_ok(
        r#"
alias x =
    y := x
    y
end
"#,
    );
}

#[test]
fn checks_size_type_is_u64() {
    assert_ok(
        r#"
--@ []u8 u64
size-of bytes =
    (len bytes)
end

--@ []u8 u8
first-byte bytes =
    bytes[0]
end

--@ []u8 []u8
tail bytes =
    bytes[1:(len bytes)]
end

--@ []u8 []u8
copy-bytes bytes =
    (new []u8 (len bytes))
end
"#,
    );
    assert_err(
        r#"
--@ []u8 i32
wrong-size bytes =
    (len bytes)
end
"#,
        "expected i32, found u64",
    );
}

#[test]
fn rejects_storing_subregion_handle_into_outer_field() {
    assert_err(
        r#"
type node =
    value i32
    next (option node)
end

--@ i32
broken-list =
    mut head := (new node)
    head.value = 1
    region scratch
        mut n := (new node)
        n.value = 99
        head.next = n
    end
    match head.next
    .none
        0
    .some n
        n.value
    end
end
"#,
        "does not outlive destination region",
    );
}

#[test]
fn rejects_escaping_aggregate_with_nested_subregion_handle() {
    assert_err(
        r#"
type holder =
    s []u8
end

--@ holder
leak-holder =
    subregion scratch
        b := (new []u8 "Alpha")
        h := (holder b)
        (escape h)
    end
end
"#,
        "value is not flat. use escape/deep",
    );
}

#[test]
fn rejects_invalidating_closure_captured_handle() {
    assert_err(
        r#"
main =
    bytes := (new []u8 "Alpha")
    get := (fn i = bytes[i] end)
    (invalidate bytes)
    (say (new []u8 [(get 0) (get 1) (get 2) (get 3) (get 4)]))
end
"#,
        "`invalidate` needs a unique handle; `bytes` is aliased",
    );
}

#[test]
fn rejects_movement_into_checkpointed_regions() {
    for (op, action) in [
        ("clone", "cloning"),
        ("copy", "copying"),
        ("transmute", "transmuting"),
        ("transmute/deep", "transmuting"),
    ] {
        for dest in ["main", "outer"] {
            let region = if dest == "outer" {
                "region outer"
            } else {
                "using main"
            };
            assert_err(
                &format!(
                    r#"
main =
  {region}
    subregion scratch
      bytes := (new []u8 1)
      out := ({op} bytes {dest})
    end
  end
end
"#
                ),
                &format!("{action} into parent region is unsound. use escape"),
            );
        }
    }
    assert_err(
        r#"
type node =
    next (option node)
end

--@ node
bad =
    subregion scratch
        n := (new node (.some (new node .none)))
        (transmute n main)
    end
end
"#,
        "use `transmute/deep`",
    );
}

#[test]
fn checks_append_slices_and_lifetimes() {
    assert_ok(
        r#"
--@ i32 []i32
build n =
    mut out := (new [..]i32 0)
    mut i := 0
    while (< i n)
        (append out i)
        i = (+ i 1)
    end
    out
end
"#,
    );
    assert_ok(
        r#"
type row =
    cells [..]i32
end

--@ i32 row
build-row n =
    mut row := (new row)
    row.cells = (new [..]i32 0)
    (append row.cells n)
    row
end

--@ i32 [][]i32
build-rows n =
    mut rows := (new [][..]i32 2)
    rows[0] = (new [..]i32 0)
    rows[1] = (new [..]i32 0)
    (append rows[0] n)
    rows
end
"#,
    );
    assert_err(
        r#"
--@ i32 i32
bad x =
    (append x 1)
end
"#,
        "`append` needs a slice",
    );
    assert_err(
        r#"
--@ i32 []i32
bad v =
    xs := (new [..]i32 0)
    (append xs v)
end
"#,
        "mutable slice",
    );
    assert_err(
        r#"
--@ i32 []i32
bad v =
    (append (new [..]i32 0) v)
end
"#,
        "mutable slice lvalue",
    );
    assert_err(
        r#"
--@ []u8 []u8
bad bytes =
    mut out := (new [..][]u8 0)
    subregion scratch
        inner := (new []u8 1)
        (append out inner)
    end
    out
end
"#,
        "`append` stores a handle from region",
    );
    assert_err(
        r#"
--@ i32 [][]i32
bad =
    subregion scratch
        mut out := (new [..][]i32 0)
        inner := (new []i32 1)
        (append out inner)
        (escape out)
    end
end
"#,
        "value is not flat. use escape/deep",
    );
    assert_err(
        r#"
--@ i32 []i32
bad v =
    mut xs := (new []i32 0)
    (append xs v)
end
"#,
        "declare it `[..]i32`",
    );
    assert_err(
        r#"
--@ i32 []i32
bad v =
    mut xs := (new [..]i32 0)
    mut view := xs[0:0]
    (append view v)
end
"#,
        "declare it `[..]i32`",
    );
    assert_err(
        r#"
--@ [..]i32 i32
bad xs =
    (append xs 1)
    0
end
"#,
        "cannot target parameter `xs`",
    );
    assert_ok(
        r#"
--@ i32 [..]i32
build n =
    (new [..]i32 [1 2 3])
end
"#,
    );
}

#[test]
fn rejects_handle_rebinding() {
    assert_err(
        r#"
type student =
    name []u8
    age u8
end

--@ student
bad =
    mut s := (new student)
    s = (new student)
    s
end
"#,
        "cannot be reassigned",
    );
    assert_err(
        r#"
--@ []i32
bad =
    mut xs := (new []i32 0)
    xs = (new []i32 1)
    xs
end
"#,
        "cannot be reassigned",
    );
    assert_ok(
        r#"
type student =
    name []u8
    age u8
end

--@ student
good =
    mut s := (new student)
    s.age = 25
    s
end
"#,
    );
}

#[test]
fn checks_map_builtin_and_lifetimes() {
    assert_ok(
        r#"
--@ []i32 []i32
double-all xs =
    (map (fn x = (* x 2) end) xs)
end

--@ []i32 i32 []i32
scale-all xs factor =
    (map (fn x = (* x factor) end) xs)
end

--@ [][]u8 [][]u8
keep-rows rows =
    (map (fn row = row end) rows)
end
"#,
    );
    assert_err(
        r#"
--@ i32 []i32
bad x =
    (map (fn y = y end) x)
end
"#,
        "`map` needs a slice",
    );
    assert_err(
        r#"
--@ []i32 []i32
bad xs =
    (map 1 xs)
end
"#,
        "`map` needs a function",
    );
    assert_err(
        r#"
--@ i32 i32 i32
add2 x y =
    (+ x y)
end

--@ []i32 []i32
bad xs =
    (map add2 xs)
end
"#,
        "`map` function takes 2 arguments, not 1",
    );
    assert_err(
        r#"
--@ []u8 []u8
only-bytes b =
    b
end

--@ []i32 []i32
bad xs =
    (map only-bytes xs)
end
"#,
        "`map` function takes []u8, found slice of i32",
    );
    assert_err(
        r#"
type (owning box) =
    rows [][]u8
end

--@ []u8 box
bad bytes =
    mut b := (new box)
    subregion scratch
        rows := (new [][]u8 [(new []u8 bytes)])
        b.rows = (map (fn row = row end) rows)
    end
    b
end
"#,
        "stores a handle from region",
    );
}

#[test]
fn rejects_types_with_no_finite_zero_value() {
    assert_err(
        r#"
type ouro =
    next ouro
    name []u8
end
"#,
        "no finite zero value",
    );
    assert_err(
        r#"
type left =
    right right
end

type right =
    left left
end
"#,
        "no finite zero value",
    );
    assert_err(
        r#"
type (chain a) =
    value a
    next (chain a)
end
"#,
        "no finite zero value",
    );
    assert_err(
        r#"
type (wrap a) =
    value a
end

type bad =
    w (wrap bad)
end
"#,
        "no finite zero value",
    );
    assert_err(
        r#"
union loop =
    recur loop
    done
end
"#,
        "no finite zero value",
    );
    assert_ok(
        r#"
type node =
    name []u8
    next (option node)
end
"#,
    );
    assert_ok(
        r#"
union open =
    done
    recur open
end
"#,
    );
}


#[test]
fn unboxed_option_handles_take_payload_region() {
    assert_ok(
        r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

main =
    mut o := (new node (.name "o"))
    mut p := (new node (.name "p"))
    region scratch
        o.next = (.some p)
        o.prev = .none
    end
end
"#,
    );
    assert_ok(
        r#"
type holder =
    maybe (option i32)
end

main =
    mut h := (new holder)
    region scratch
        h.maybe = (.some 1)
    end
end
"#,
    );
    assert_err(
        r#"
type node =
    name []u8
    next (option node)
end

type holder =
    maybe (option node)
end

main =
    mut h := (new holder)
    n := (node "x" .none)
    region scratch
        h.maybe = (.some n)
    end
end
"#,
        "does not outlive destination",
    );
}

const LINK_NODE: &str = r#"
type node =
    name []u8
    next (option node)
end

--@ node node void
link a b =
    a.next = (.some b)
end
"#;

#[test]
fn function_handle_stores_alias_arguments() {
    assert_err(
        &format!(
            r#"
{LINK_NODE}

bad =
    mut a := (new node)
    mut b := (new node)
    (link a b)
    (invalidate b)
end
"#
        ),
        "aliased",
    );
}

#[test]
fn function_handle_stores_require_outlives() {
    assert_err(
        &format!(
            r#"
{LINK_NODE}

bad =
    region long
        mut a := (new node)
        region short
            mut b := (new node)
            (link a b)
        end
    end
end
"#
        ),
        "does not outlive destination region",
    );
}

#[test]
fn function_handle_stores_keep_destination_refs() {
    assert_err(
        &format!(
            r#"
{LINK_NODE}

bad =
    subregion s
        mut a := (new node)
        mut b := (new node)
        (link a b)
        (escape a)
    end
end
"#
        ),
        "value is not flat. use escape/deep",
    );
}

#[test]
fn function_handle_stores_propagate() {
    assert_err(
        &format!(
            r#"
{LINK_NODE}

--@ node node void
link-matched a b =
    match a.next
    .none
        a.next = (.some b)
    .some x
        x.next = (.some b)
    end
end

bad =
    mut a := (new node)
    mut b := (new node)
    (link-matched a b)
    (invalidate b)
end
"#
        ),
        "aliased",
    );
    assert_ok(&format!(
        r#"
{LINK_NODE}

--@ node node void
link-from-field a b =
    a.next = b.next
end

main =
    mut a := (new node)
    mut b := (new node)
    (link-from-field a b)
    (invalidate b)
end
"#
    ));
    assert_err(
        &format!(
            r#"
{LINK_NODE}

--@ node node void
link-via a b =
    (link a b)
end

bad =
    mut a := (new node)
    mut b := (new node)
    (link-via a b)
    (invalidate b)
end
"#
        ),
        "aliased",
    );
    assert_err(
        &format!(
            r#"
{LINK_NODE}

--@ node node i32 void
link-rec a b n =
    if (< n 0)
        (link-base a b)
    else
        (link-rec a b (- n 1))
    end
end

--@ node node void
link-base a b =
    a.next = (.some b)
end

bad =
    mut a := (new node)
    mut b := (new node)
    (link-rec a b 2)
    (invalidate b)
end
"#
        ),
        "aliased",
    );
    assert_ok(&format!(
        r#"
{LINK_NODE}

main =
    region scratch
        mut a := (new node)
        mut b := (new node)
        (link a b)
    end
end
"#
    ));
}

#[test]
fn closure_store_param_aliases() {
    assert_err(
        &format!(
            r#"
{LINK_NODE}

bad =
    mut a := (new node)
    mut b := (new node)
    link := (fn x = a.next = (.some x) end)
    (link b)
    (invalidate b)
end
"#
        ),
        "closure cannot store",
    );
}

#[test]
fn closure_store_param_outlives() {
    assert_err(
        &format!(
            r#"
{LINK_NODE}

bad =
    region long
        mut a := (new node)
        link := (fn x = a.next = (.some x) end)
        region short
            mut b := (new node)
            (link b)
        end
    end
end
"#
        ),
        "closure cannot store",
    );
}

#[test]
fn closure_store_param_destination_outlives() {
    assert_err(
        &format!(
            r#"
{LINK_NODE}

bad =
    region long
        mut b := (new node)
        region short
            mut a := (new node)
            attach := (fn x = x.next = (.some a) end)
            (attach b)
        end
    end
end
"#
        ),
        "closure cannot store",
    );
}

#[test]
fn tracks_loaded_handle_pointee_regions() {
    assert_err(
        r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

main =
    region long
        mut o := (new node (.name "long"))
        region short
            mut x := (new node (.name "short"))
            x.next = (.some o)
            match x.next
            .some same-o
                same-o.prev = (.some x)
            .none
                (say "none")
            end
        end
    end
end
"#,
        "does not outlive destination region",
    );
}

#[test]
fn checks_tables_and_lifetimes() {
    assert_ok(
        r#"
type holder =
    entries (table i32 []u8)
end

lookup o fallback =
    match o
    .some v
        v
    .none
        fallback
    end
end

main =
    mut t := (new (table i32 []u8))
    t[1] = (new []u8 "one")
    t[2] = (new []u8 "two")
    t[1] = (new []u8 "uno")
    mut names := (new (table []u8 i32))
    names[(new []u8 "a")] = 10
    mut h := (new holder)
    h.entries[3] = (new []u8 "three")
    mut rows := (new [](table bool i32) 1)
    rows[0][true] = 7
    a := (lookup t[1] (new []u8 ""))
    b := (len names)
    c := (lookup h.entries[3] (new []u8 ""))
    d := (len rows[0])
end
"#,
    );
    assert_err(
        r#"
main =
    mut t := (new (table []i32 i32))
end
"#,
        "table key type must be a scalar or `[]u8`",
    );
    assert_err(
        r#"
main =
    t := (new (table i32 i32))
    _ := t.keys
end
"#,
        "cannot access field `keys` on a table",
    );
    assert_err(
        r#"
main =
    t := (new (table i32 i32) 1)
end
"#,
        "`new` table initializer does not accept values",
    );
    assert_err(
        r#"
main =
    mut t := (new (table i32 [..]i32))
    (append t[1] 2)
end
"#,
        "`append` cannot target a table entry",
    );
    assert_err(
        r#"
main =
    region outer
        mut t := (new (table i32 []u8))
        subregion short
            v := (new []u8 "x")
            t[1] = v
        end
    end
end
"#,
        "stores a handle from region `short`",
    );
    assert_err(
        r#"
main =
    region outer
        mut t := (new (table []u8 i32))
        subregion short
            k := (new []u8 "x")
            t[k] = 1
        end
    end
end
"#,
        "`table key` stores a handle from region `short`",
    );
    assert_err(
        r#"
main =
    t := (new (table i32 i32))
    c := (copy t main)
end
"#,
        "`copy` cannot copy owning type",
    );
}

#[test]
fn checks_table_entries() {
    assert_ok(
        r#"
type holder =
    rows (table i32 []u8)
end

main =
    mut t := (new (table i32 []u8))
    t[2] = (new []u8 "two")
    t[1] = (new []u8 "one")
    es := (table-entries t)
    a := es[0].key
    b := es[0].value[0]
    c := (len es)
    mut names := (new (table []u8 bool))
    names[(new []u8 "a")] = true
    ne := (table-entries names)
    k := ne[0].key[0]
    v := ne[0].value
    mut h := (new holder)
    h.rows[4] = (new []u8 "x")
    he := (table-entries h.rows)
    d := he[0].value[0]
    empty := (table-entries (new (table bool f64)))
    n := (len empty)
end
"#,
    );
    assert_err(
        r#"
main =
    x := 1
    e := (table-entries x)
end
"#,
        "`table-entries` needs a table",
    );
    assert_err(
        r#"
main =
    e := (table-entries)
end
"#,
        "`table-entries` takes 1 argument, not 0",
    );
    assert_err(
        r#"
main =
    mut t := (new (table i32 i32))
    e := (table-entries t)
    (invalidate t)
end
"#,
        "`invalidate` needs a unique handle; `t` is aliased",
    );
    assert_err(
        r#"
main =
    e := (new (table-entry i32 i32))
end
"#,
        "`new` cannot construct a table entry",
    );
    assert_err(
        r#"
main =
    e := (table-entry 1 2)
end
"#,
        "`table-entry` is a type, not a function",
    );
    assert_err(
        r#"
main =
    subregion scratch
        mut t := (new (table i32 i32))
        t[1] = 2
        e := (table-entries t)
        (escape e)
    end
end
"#,
        "value is not flat. use escape/deep",
    );
    assert_err(
        r#"
type table-entry =
    key i32
end
"#,
        "is a built-in type and cannot be redeclared",
    );
}

#[test]
fn checks_tour_example() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/tour.mk");
    let program = load_file(&path).unwrap();
    let errors = check(&program);
    assert!(errors.is_empty(), "expected no errors, got {errors:?}");
}

#[test]
fn function_handle_stores_bidirectional_aliases_arguments() {
    assert_err(
        r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

--@ node node void
link a b =
    a.next = (.some b)
    b.prev = (.some a)
end

bad =
    mut a := (new node)
    mut b := (new node)
    (link a b)
    (invalidate b)
end
"#,
        "aliased",
    );
}

#[test]
fn loaded_field_store_uses_inline_aliasing() {
    assert_ok(
        r#"
type node =
    name []u8
    next (option node)
end

--@ node node void
link-from-field a b =
    a.next = b.next
end

main =
    mut a := (new node)
    mut b := (new node)
    (link-from-field a b)
    (invalidate b)
end
"#,
    );
}

#[test]
fn rejects_callee_allocation_stored_into_parameter_in_nested_region() {
    assert_err(
        r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

--@ node void
rename x =
    x.name = (new []u8 "zz")
end

main =
    mut a := (new node)
    region tmp
        (rename a)
    end
    (say a.name)
end
"#,
        "outlive",
    );
    assert_ok(
        r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

--@ node void
rename x =
    x.name = (new []u8 "zz")
end

main =
    mut a := (new node)
    (rename a)
    (say a.name)
end
"#,
    );
    assert_ok(
        r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

type (owning list) =
    head (option node)
end

--@ list void
fill l =
    using l
        l.head = (.some (new node))
    end
end

main =
    mut l := (list .none)
    region tmp
        (fill l)
    end
    match l.head
    .some n
        (say n.name)
    .none
        (say "-")
    end
end
"#,
    );
}

#[test]
fn return_values_keep_parameter_regions() {
    assert_err(
        r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

--@ node (option node)
next-of x =
    x.next
end

main =
    mut v := (new node)
    v.next = (.some v)
    region r
        match (next-of v)
        .some a
            a.name = (new []u8 "zz")
        .none
            (say "-")
        end
    end
    (say v.name)
end
"#,
        "outlive",
    );
    assert_ok(
        r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

--@ node (option node)
next-of x =
    x.next
end

main =
    mut v := (new node)
    v.next = (.some v)
    match (next-of v)
    .some a
        a.name = (new []u8 "zz")
    .none
        (say "-")
    end
    (say v.name)
end
"#,
    );
}

#[test]
fn invalidating_owner_makes_storage_bindings_unusable() {
    let base = r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

type (owning list) =
    head (option node)
end

main =
    mut l := (list .none)
    using l
        mut n := (new node (.name "n"))
        l.head = (.some n)
    end
    (invalidate l)
%s
end
"#;
    assert_err(
        &base.replace("%s", "    (say n.name)"),
        "storage",
    );
    assert_ok(&base.replace("%s", ""));
}

#[test]
fn rejects_invalidator_when_storage_handle_escaped() {
    assert_err(
        r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

type (owning list) =
    head (option node)
end

main =
    mut l := (list .none)
    mut outer := (new node (.name "outer"))
    using l
        mut inner := (new node (.name "inner"))
        outer.next = (.some inner)
    end
    (invalidate l)
end
"#,
        "storage",
    );
    assert_err(
        r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

type (owning list) =
    head (option node)
end

--@ node node void
link a b =
    a.next = (.some b)
end

main =
    mut l := (list .none)
    mut outer := (new node (.name "outer"))
    using l
        mut inner := (new node (.name "inner"))
        (link outer inner)
    end
    (invalidate l)
end
"#,
        "storage",
    );
}

#[test]
fn consuming_owner_makes_storage_bindings_unusable() {
    let base = r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

type (owning list) =
    head (option node)
end

--@ list void
sink (consume l) =
    (invalidate l)
end

main =
    mut l := (list .none)
    using l
        mut n := (new node (.name "n"))
        l.head = (.some n)
    end
    (sink l)
%s
end
"#;
    assert_err(&base.replace("%s", "    (say n.name)"), "storage");
    assert_ok(&base.replace("%s", ""));
}

#[test]
fn clone_preserves_self_reference_aliasing() {
    assert_err(
        r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

main =
    mut a := (new node (.name "a"))
    a.next = (.some a)
    b := (clone a main)
    (invalidate b)
end
"#,
        "aliased",
    );
    assert_ok(
        r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

main =
    mut a := (new node (.name "a"))
    b := (clone a main)
    (invalidate b)
end
"#,
    );
}

#[test]
fn rejects_unboxed_variant_callee_allocation_stored_into_parameter() {
    let base = r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

--@ node void
attach x =
    mut n := (new node (.name "n"))
    x.next = (.some n)
end

main =
    mut v := (new node (.name "v"))
    %s
    (say v.name)
end
"#;
    assert_err(
        &base.replace("%s", "region r\n        (attach v)\n    end"),
        "outlive",
    );
    assert_ok(&base.replace("%s", "(attach v)"));
}

#[test]
fn later_store_into_node_visible_through_existing_handle() {
    let base = r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

main =
  region long
    mut m := (new node)
    region mid
      mut o := (new node)
      mut x := (new node)
      x.next = (.some o)
      o.next = (.some m)
      match x.next
      .some a
        match a.next
        .some b
          %s
        .none
          (say "-")
        end
      .none
        (say "-")
      end
    end
  end
end
"#;
    assert_err(
        &base.replace("%s", "b.prev = (.some x)"),
        "outlive",
    );
    assert_ok(&base.replace("%s", ""));
}

#[test]
fn checks_top_level_fixed_arrays() {
    assert_ok(
        r#"
--@ [4]i32
nums = [10 20 30 40]

--@ [2][]u8
words = ["hi" "yo"]

--@ [4]i32
blank = ([4]i32)

--@ [2]i32
fresh = ([2]i32 [7 8])

--@ []i32 u64
count slice =
    (len slice)
end

main =
    a := (len nums)
    b := nums[1]
    c := nums[1:3]
    d := (count nums)
    e := (count (copy nums main))
    f := (len blank)
    g := fresh[1]
    (say words[0])
    0
end
"#,
    );
}

#[test]
fn rejects_fixed_array_length_mismatches() {
    assert_err(
        "--@ [4]i32\nnums = [1 2 3]\n",
        "needs exactly 4 elements",
    );
    assert_err(
        "--@ [4]i32\nnums = [1 2 3 4 5]\n",
        "needs exactly 4 elements",
    );
    assert_err(
        "--@ [4]i32\nnums = ([4]i32 [1 2 3])\n",
        "needs exactly 4 elements",
    );
    assert_err(
        "main =\n    nums := (new [4]i32 4)\n    0\nend\n",
        "fixed arrays are stack or static values",
    );
    assert_err(
        "--@ [4]i32\nnums = (new [4]i32 4)\n",
        "top-level values cannot allocate",
    );
}

#[test]
fn fixed_arrays_are_stack_and_static_values() {
    assert_ok(
        r#"
--@ [4]i32 i32
f xs =
    xs[0]
end

--@ [4]i32
f2 = ([4]i32)

type holder =
    items [4]i32
end
"#,
    );
    assert_err(
        "main =\n    --@ [4]i32\n    xs := (new [4]i32)\n    0\nend\n",
        "fixed arrays are stack or static values",
    );
    assert_ok(
        "--@ [4]i32\nnums = [1 2 3 4]\nmain =\n    xs := nums\n    0\nend\n",
    );
}

#[test]
fn rejects_fixed_array_moves_and_growth() {
    let base = "--@ [4]i32\nnums = [1 2 3 4]\n\nmain =\n%s\n    0\nend\n";
    assert_err(
        &base.replace("%s", "    (append nums 5)"),
        "`append` cannot grow fixed array",
    );
    assert_err(
        &base.replace("%s", "    (clone nums main)"),
        "`clone` is not supported for fixed array type",
    );
    assert_err(
        &base.replace("%s", "    (transmute nums main)"),
        "`transmute` is not supported for fixed array type",
    );
    assert_err(
        &base.replace("%s", "    (transmute/deep nums main)"),
        "`transmute/deep` is not supported for fixed array type",
    );
    assert_err(
        &base.replace("%s", "    (invalidate nums)"),
        "`invalidate` is not supported for fixed array type",
    );
    assert_ok(&base.replace(
        "%s",
        "    subregion scratch\n        (escape nums)\n    end",
    ));
}

#[test]
fn checks_fixed_array_constructors_and_slice_parameters() {
    assert_ok(
        r#"
type point =
    x i32
    y i32
end

--@ []i32 i32
get-first xs =
    xs[0]
end

--@ []i32 i32
set-first xs =
    xs[0] = 99
    0
end

--@ []u8 u64
byte-len bytes =
    (len bytes)
end

main =
    explicit := ([2]i32 [2 7])
    inferred := ([]i32 [2 7])
    blank := ([2]i32)
    list := [2 7]
    points := ([1]point [(point 1 2)])
    fixed := [1 2 3]
    flex := (new []i32 3)
    grow := (new [..]i32 3)
    (set-first fixed)
    (set-first flex)
    (set-first grow)
    a := (get-first fixed)
    b := (get-first flex)
    c := (get-first grow)
    d := (byte-len "abc")
    (say "ok")
    0
end
"#,
    );
}

#[test]
fn rejects_scalar_new_with_and_without_initializers() {
    for value in ["i32", "i32 42", "u8 4", "bool true", "f64 1.5"] {
        assert_err(
            &format!("main =\n  x := (new {value})\nend\n"),
            "cannot allocate scalar type",
        );
    }
}

#[test]
fn rejects_invalid_region_allocations_and_growable_initializers() {
    for src in [
        "x = (new i32 1)\n",
        "x = (new []i32 2)\n",
        "x = (new [..]i32 2)\n",
    ] {
        assert_err(src, "top-level values cannot allocate");
    }
    assert_err(
        "main =\n    xs := (new [2]i32)\n    0\nend\n",
        "fixed arrays are stack or static values",
    );
    assert_err(
        "main =\n    xs := (new [2]i32 [1 2])\n    0\nend\n",
        "fixed arrays are stack or static values",
    );
    assert_err(
        "main =\n    xs := ([..]i32 [1 2 3])\n    0\nend\n",
        "`[..]T` values can only be created with `new`",
    );
    assert_err(
        r#"
--@ [..]i32 i32
consume-grow xs =
    0
end

main =
    (consume-grow [1 2 3])
    0
end
"#,
        "growable `[..]T` values must be created with `new`",
    );
}

#[test]
fn rejects_invalid_format_and_print_calls() {
    assert_err(
        "main =\n    (format)\nend\n",
        "`format` takes at least 1 argument",
    );
    assert_err(
        "main =\n    (println)\nend\n",
        "`println` takes at least 1 argument",
    );
    assert_err(
        "main =\n    (format \"{} {}\" 1)\nend\n",
        "2 placeholder(s), but 1 argument(s) were given",
    );
    assert_err(
        "main =\n    (format \"{}\" 1 2)\nend\n",
        "1 placeholder(s), but 2 argument(s) were given",
    );
    assert_err(
        "main =\n    (println \"{}\" 1 2)\nend\n",
        "1 placeholder(s), but 2 argument(s) were given",
    );
    assert_err(
        "main =\n    (println \"{\" 1)\nend\n",
        "invalid `{` brace",
    );
    assert_err(
        "main =\n    (println \"}\")\nend\n",
        "unmatched `}` brace",
    );
    assert_err(
        "--@ []u8\nfmt = \"{}\"\nmain =\n    (format fmt 1 2)\nend\n",
        "format template must be a string literal when multiple arguments are given",
    );
    assert_err(
        "type point =\n    x i32\nend\nmain =\n    p := (new point (.x 1))\n    (println p)\nend\n",
        "cannot format value of type point",
    );
    assert_err(
        "--@ (t type) (x t)\nshow t x =\n    (println x)\nend\nmain =\n    (show i32 1)\nend\n",
        "cannot format value of type t",
    );
    assert_err(
        "main =\n    (println (new []i32 1))\nend\n",
        "cannot format value of type []i32",
    );
}

#[test]
fn rejects_invalid_numeric_builtin_calls() {
    assert_err(
        "--@ i32 i64 i32\nbad a b =\n    (min a b)\nend\n",
        "`min` needs matching numeric types",
    );
    assert_err(
        "--@ i32 u32 i32\nbad a b =\n    (clamp a b 0)\nend\n",
        "`clamp` needs matching numeric types",
    );
    assert_err(
        "--@ u32 u32\nbad x =\n    (abs x)\nend\n",
        "`abs` needs a signed integer or float, found u32",
    );
    assert_err(
        "--@ u64 u64\nbad x =\n    (abs x)\nend\n",
        "`abs` needs a signed integer or float, found u64",
    );
    assert_err(
        "--@ f64 f64 f64\nbad a b =\n    (mod a b)\nend\n",
        "`mod` needs integer types, found f64",
    );
    assert_err(
        "--@ (t type) (x t)\nbad t x =\n    (abs x)\nend\n",
        "`abs` needs concrete numeric types, found t",
    );
    assert_err(
        "--@ (t type) (a t) (b t)\nbad t a b =\n    (min a b)\nend\n",
        "`min` needs concrete numeric types, found t",
    );
    assert_err(
        "main =\n    (mod \"a\" 2)\nend\n",
        "`mod` needs numeric arguments",
    );
    assert_err(
        "main =\n    (abs true)\nend\n",
        "`abs` needs numeric arguments",
    );
    assert_err(
        "main =\n    (mod 1)\nend\n",
        "`mod` takes 2 arguments, not 1",
    );
    assert_ok(
        "--@ i64\nx = (min 1 2)\nend\n",
    );
    assert_ok(
        "--@ f32\nx = (abs 1.5)\nend\n",
    );
    assert_ok(
        "main =\n    (println \"{} {} {} {}\" (abs -3) (min 4 2) (max 1 5) (clamp 9 1 4))\nend\n",
    );
}

#[test]
fn rejects_reserved_builtin_names() {
    assert_err(
        "format = 1\n",
        "`format` is reserved and cannot be defined or bound",
    );
    assert_err(
        "--@ i32 i32\nprint x = x\nend\n",
        "`print` is reserved and cannot be defined or bound",
    );
    assert_err(
        "type abs =\n    x i32\nend\n",
        "`abs` is reserved and cannot be defined or bound",
    );
    assert_err(
        "type (pair format) =\n    x i32\nend\n",
        "`format` is reserved and cannot be defined or bound",
    );
    assert_err(
        "--@ i32 i32\nf format =\n    format\nend\n",
        "`format` is reserved and cannot be defined or bound",
    );
    assert_err(
        "main =\n    mut clamp := 1\n    clamp\nend\n",
        "`clamp` is reserved and cannot be defined or bound",
    );
    assert_err(
        "main =\n    match (.some 1)\n    .some format\n        format\n    .none\n        0\n    end\nend\n",
        "`format` is reserved and cannot be defined or bound",
    );
}

#[test]
fn escape_retracts_region_allocations_but_not_stack_slots() {
    assert_err(
        r#"
main =
  subregion s
    bytes := "abc"
    (escape bytes)
  end
end
"#,
        "cannot escape stack storage",
    );
    let src = r#"
main =
  subregion s
    bytes := "abc"
    keep := (new []u8 3)
    result := (escape keep)
    (println "{} {}" bytes[0] result[0])
  end
end
"#;
    assert_ok(src);
    assert_err(&src.replace("\"abc\"", "(new []u8 3)"), "invalidated");
}

const CHECKPOINT_TYPES: &str = r#"
type point =
  x i32
end
type bag =
  p point
  xs [..]i32
  label []u8
end
--@ i32 point
mk n =
  (point n)
end
"#;

#[test]
fn rejects_parent_fresh_stores_and_growth() {
    for stmt in [
        "b.p = (point 2)",
        "b.p = (mk 2)",
        "b.label = \"abc\"",
        "ps[0] = (mk 2)",
        "(append b.xs 1)",
        "(append xs 1)",
        "using outer\n      x := (new point 0)\n    end",
    ] {
        assert_err(
            &format!(
                r#"{CHECKPOINT_TYPES}
main =
  region outer
    mut b := (new bag)
    mut ps := (new []point 1)
    mut xs := (new [..]i32 0)
    subregion scratch
      {stmt}
    end
  end
end
"#
            ),
            "into parent region is unsound. use escape",
        );
    }
}

#[test]
fn rejects_allocating_calls_through_wrappers() {
    for stmt in ["b.p = (mk 2)", "b.p = (point 3)", "(append b.xs 1)"] {
        let src = format!(
            r#"{CHECKPOINT_TYPES}
--@ bag void
fill b =
  {stmt}
end
--@ bag bag void
wrap a b =
  (fill b)
end
main =
  mut outer := (new bag)
  subregion scratch
    inner := (new bag)
    (wrap inner outer)
  end
end
"#
        );
        assert_err(&src, "into parent region is unsound. use escape");
        assert_ok(&src.replace("(wrap inner outer)", "(wrap outer inner)"));
    }
}

#[test]
fn rejects_explicit_parent_allocation_in_called_functions() {
    for stmt in [
        "x := (clone p main)",
        "using main\n    x := (new point 2)\n  end",
    ] {
        assert_err(
            &format!(
                r#"{CHECKPOINT_TYPES}
--@ point void
allocate p =
  {stmt}
end
main =
  subregion scratch
    (allocate (point 1))
  end
end
"#
            ),
            "into parent region is unsound. use escape",
        );
    }
}

#[test]
fn checkpoint_allows_other_arenas_owned_storage_and_existing_values() {
    assert_ok(&format!(
        r#"{CHECKPOINT_TYPES}
type (owning owner) =
  p point
  xs [..]i32
end
--@ bag point void
put b p =
  b.p = p
end
main =
  mut b := (new bag)
  mut o := (new owner)
  p := (new point 1)
  region other
    b.p = (mk 2)
    subregion s
      b.p = (point 3)
      q := (clone p main)
    end
  end
  subregion scratch
    b.p = p
    (put b p)
    b.p.x = 4
    o.p = (mk 5)
    (append o.xs 1)
    using o
      o.p = (new point 6)
    end
    tmp := (clone p scratch)
    kept := (escape tmp)
    b.p = (mk 7)
  end
end
"#
    ));
}

#[test]
fn checkpoint_checks_all_possible_backing_regions() {
    for stmt in ["(grow b)", "(fill h.b)", "(append b.xs 1)"] {
        let src = format!(
            r#"{CHECKPOINT_TYPES}
type holder =
  b bag
end
--@ bag void
grow b =
  (append b.xs 1)
end
--@ bag void
fill b =
  b.p = (point 7)
end
main =
  p := (new point 0)
  region outer
    mut b := (new bag (.p p))
    subregion scratch
      h := (new holder b)
      {stmt}
    end
  end
end
"#
        );
        assert_err(&src, "into parent region is unsound. use escape");
    }
}

#[test]
fn checkpoint_tracks_named_and_owned_arenas_through_calls() {
    let src = format!(
        r#"{CHECKPOINT_TYPES}
type (owning owner) =
  p point
end
--@ owner void
fill o =
  o.p = (point 8)
end
--@ void
make-temp =
  using pool
    p := (new point 2)
  end
end
main =
  mut o := (new owner)
  region pool
    subregion scratch
      (fill o)
      (make-temp)
    end
  end
end
"#
    );
    assert_err(&src, "into parent region is unsound. use escape");
    assert_ok(&src.replace("(make-temp)", "(fill o)"));
    assert_err(
        &src.replace("region pool", "using o")
            .replace("(make-temp)", "(fill o)"),
        "into parent region is unsound. use escape",
    );
}

#[test]
fn a_nested_full_region_does_not_unlock_an_open_checkpoint() {
    let src = format!(
        r#"{CHECKPOINT_TYPES}
main =
  region outer
    mut b := (new bag)
    subregion first
      mut c := (new bag)
      subregion second
        region independent
          b.p = (mk 2)
          c.p = (mk 3)
        end
      end
    end
  end
end
"#
    );
    for other in ["b.p = (mk 2)", "c.p = (mk 3)"] {
        assert_err(
            &src.replace(other, ""),
            "into parent region is unsound. use escape",
        );
    }
}

#[test]
fn rejects_implicit_option_allocation_into_parent() {
    for value in ["42", "(wrap 42)", "(.some 42)"] {
        assert_err(
            &format!(
                r#"
type holder =
  number (option i32)
end
--@ i32 (option i32)
wrap i =
  i
end
main =
  mut h := (new holder)
  subregion s
    h.number = {value}
  end
end
"#
            ),
            "into parent region is unsound. use escape",
        );
    }
}

#[test]
fn indirect_calls_preserve_allocation_effects() {
    for call in ["(f b)", "(apply grow b)", "(push 1)"] {
        assert_err(
            &format!(
                r#"{CHECKPOINT_TYPES}
type handler =
  fn bag void
end
--@ bag void
grow b =
  (append b.xs 1)
end
--@ handler bag void
apply f b =
  (f b)
end
main =
  mut b := (new bag)
  f := grow
  push := (fn n = (append b.xs n) end)
  subregion s
    {call}
  end
end
"#
            ),
            "into parent region is unsound. use escape",
        );
    }
}

#[test]
fn rejects_growth_via_map_and_table_insert() {
    assert_err(
        &format!(
            r#"{CHECKPOINT_TYPES}
--@ bag i32
push b =
  (append b.xs 1)
  1
end
main =
  b := (new bag)
  subregion s
    bs := (new []bag [b])
    results := (map push bs)
  end
end
"#
        ),
        "into parent region is unsound. use escape",
    );
    let src = r#"
main =
  mut t := (new (table i32 i32))
  using t
    subregion scratch
      t[1] = 2
    end
  end
end
"#;
    assert_err(src, "into parent region is unsound. use escape");
    assert_ok(&src.replace("using t", "using main"));
}

#[test]
fn conditional_escape_does_not_unlock_other_paths() {
    assert_err(
        &format!(
            r#"{CHECKPOINT_TYPES}
--@ bool void
run flag =
  mut b := (new bag)
  subregion s
    if flag
      temp := (new point 0)
      kept := (escape temp)
    end
    b.p = (mk 2)
  end
end
"#
        ),
        "into parent region is unsound. use escape",
    );
}

#[test]
fn required_region_can_be_the_callers_checkpointed_arena() {
    assert_err(
        r#"
--@ void
work =
  subregion s
    using pool
      tmp := (new []i32 2)
    end
  end
end
main =
  region pool
    (work)
  end
end
"#,
        "into parent region is unsound. use escape",
    );
}

#[test]
fn growth_uses_the_slices_actual_backing() {
    let src = r#"
type (owning owner) =
  xs [..]i32
end
--@ owner void
grow o =
  (append o.xs 1)
end
main =
  xs := (new [..]i32 0)
  mut o := (new owner xs)
  subregion s
    (grow o)
  end
end
"#;
    assert_err(src, "into parent region is unsound. use escape");
    assert_ok(&src.replace("(new owner xs)", "(new owner)"));
}

#[test]
fn flat_escape_checks_the_allocations_bytes() {
    let src = r#"
enum color =
  red
  blue
end
type point =
  x i32
end
type box =
  inner point
end
type paint =
  tint color
end
main =
  subregion s
    v := (new TARGET)
    result := (escape v)
  end
end
"#;
    for target in ["box", "paint", "[]point 1", "(option []u8)", "(result i32 point)"] {
        let program = src.replace("TARGET", target);
        assert_err(&program, "value is not flat. use escape/deep");
        assert_ok(&program.replace("(escape v)", "(escape/deep v)"));
    }
    for target in ["point", "[]i32 2", "color", "(option i32)"] {
        assert_ok(&src.replace("TARGET", target));
    }
}

#[test]
fn deep_escape_rejects_untraceable_types_and_short_lived_children() {
    assert_err(
        r#"
type holder =
  items (table i32 i32)
end
main =
  subregion scratch
    v := (new holder)
    (escape/deep v)
  end
end
"#,
        "table",
    );
    assert_err(
        r#"
type point =
  x i32
end
type box =
  child point
end
main =
  short := (point 7)
  subregion s
    b := (new box short)
    (escape/deep b)
  end
end
"#,
        "does not outlive",
    );
}

#[test]
fn deep_escape_accepts_self_cycles_and_preserves_older_regions() {
    assert_ok(
        r#"
type node =
  next (option node)
end
--@ node node
keep old =
  subregion s
    (escape/deep old)
  end
end
main =
  subregion s
    mut child := (new node)
    child.next = (.some child)
    (escape/deep child)
  end
end
"#,
    );
}

#[test]
fn escape_deep_warns_only_for_recursion() {
    let src = r#"
type point =
  x i32
end
--@ i32 point
build n =
  if (> n 0)
    subregion s
      item := (step (- n 1))
      (escape/deep item)
    end
  else
    (new point 0)
  end
end
--@ i32 point
step n =
  (build n)
end
main =
  p := (build 2)
end
"#;
    let warnings = |source: &str| monk::check_typed(&parse(source).unwrap()).unwrap().warnings;
    let found = warnings(src);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].message, "escape/deep in recursion revisits values at every level. Consider a wrapper region and one clone at the end.");
    assert_eq!(warnings(&src.replace("(step (- n 1))", "(build (- n 1))")).len(), 1);
    assert!(warnings(&src.replace("(build n)", "(new point n)")).is_empty());
    assert!(warnings(&src.replace("escape/deep", "escape")).is_empty());
}

#[test]
fn older_stack_escape_keeps_its_fresh_return_summary() {
    let source = format!(r#"{CHECKPOINT_TYPES}
--@ i32 point
build n =
  older := (point n)
  subregion s
    (escape older)
  end
end
main =
  mut b := (new bag)
  subregion s
    b.p = (build 9)
  end
end
"#);
    assert_err(&source, "into parent region is unsound");
}

#[test]
fn escaping_an_older_handle_does_not_grant_creator_rights() {
    for form in ["escape", "escape/deep"] {
        let program = format!(r#"
main =
  old := (new []i32 4)
  subregion s
    alias := ({form} old)
    (invalidate alias)
  end
  (println "{{}}" old[0])
end
"#);
        assert_err(&program, "creator rights");
    }
}

#[test]
fn deep_escape_checks_children_updated_after_construction() {
    let source = r#"
type point =
  x i32
end
type inner =
  p point
end
type box =
  ref inner
end
main =
  short := (point 7)
  subregion s
    mut p := (new inner)
    b := (new box p)
    p.p = short
    out := (escape/deep b)
    (println "{}" out.ref.p.x)
  end
end
"#;
    assert_err(source, "does not outlive");
    assert_ok(&source.replace("(point 7)", "(new point 7)"));
}

const MOVE_TYPES: &str = r#"
type point =
  x i32
end
type pair =
  a point
  b point
end
type (owning packet) =
  p point
end
"#;

#[test]
fn shallow_movement_checks_the_children_instead_of_the_header() {
    for form in ["copy", "transmute"] {
        let source = format!(r#"{MOVE_TYPES}
main =
  region long
    older := (new point 1)
    region short
      p := (new pair older older)
      result := ({form} p long)
    end
  end
end
"#);
        assert_ok(&source);
        for fields in ["older (new point 2)", "older", ""] {
            assert_err(&source.replace("older older", fields), "outlives destination");
        }
    }
}

#[test]
fn shallow_transmute_distinguishes_owned_storage_and_unrelated_children() {
    let source = format!(r#"{MOVE_TYPES}
main =
  region long
    region short
      p := (new packet)
      result := (transmute p long)
    end
  end
end
"#);
    assert_ok(&source);
    assert_err(&source.replace("(new packet)", "(new packet (new point 5))"), "outlives destination");
}

#[test]
fn deep_transmute_requires_exclusive_access_to_moved_children() {
    for (setup, alias) in [
        ("p := (new pair)", "q := p.a"),
        ("child := (new point 1)\n      p := (new pair child child)", ""),
        ("p := (new pair)", "q := (new pair p.a p.b)"),
        ("p := (new pair)", "q := (copy p short)"),
    ] {
        let source = format!(r#"{MOVE_TYPES}
main =
  region long
    region short
      {setup}
      {alias}
      result := (transmute/deep p long)
    end
  end
end
"#);
        assert_err(&source, "aliased");
    }
}

#[test]
fn deep_transmute_checks_unmoved_children_and_accepts_internal_cycles() {
    let source = format!(r#"{MOVE_TYPES}
main =
  region long
    region middle
      outer := (new point 1)
      region short
        p := (new pair outer outer)
        result := (transmute/deep p long)
      end
    end
  end
end
"#);
    assert_err(&source, "outlives destination");
    assert_ok(&source.replace("p long", "p middle"));
    let cycle = r#"
type node =
  next (option node)
end
main =
  region short
    mut p := (new node)
    p.next = (.some p)
    moved := (transmute/deep p main)
  end
end
"#;
    assert_ok(cycle);
    assert_err(&cycle.replace("moved :=", "alias := p\n    moved :="), "aliased");
}

#[test]
fn move_checks_follow_consumed_arguments_through_calls() {
    let source = format!(r#"{MOVE_TYPES}
--@ pair pair
move-pair (consume p) =
  (transmute/deep p main)
end
--@ pair pair
forward (consume x) =
  (move-pair x)
end
main =
  region short
    p := (new pair)
    saved := (forward p)
  end
end
"#);
    assert_ok(&source);
    assert_err(&source.replace("saved :=", "alias := p.a\n    saved :="), "aliased");
    assert_err(&source.replace("transmute/deep", "transmute"), "outlives destination");
}

#[test]
fn shallow_and_deep_results_record_the_destination_region() {
    let source = format!(r#"{MOVE_TYPES}
--@ point
make =
  p := (new point 0)
  (OP p main)
end
main =
  p := (make)
end
"#);
    for form in ["copy", "clone", "transmute", "transmute/deep"] {
        let program = parse(&source.replace("OP", form)).unwrap();
        let checked = monk::check_typed(&program).unwrap();
        let summary = &checked.values["make"].sig.as_ref().unwrap().summary;
        assert!(summary.returns.contains(&monk::summary::Origin::Main));
    }
}

#[test]
fn deep_transmute_rejects_borrowed_children_hidden_by_calls_and_views() {
    let source = format!(r#"{MOVE_TYPES}
--@ point pair
wrap p =
  (new pair p p)
end
main =
  region scratch
    child := (new point 0)
    root := (wrap child)
    moved := (transmute/deep root main)
    (println "{{}}" child.x)
  end
end
"#);
    assert_err(&source, "aliased");
    assert_err(r#"
main =
  region scratch
    bytes := (new []u8 "hello")
    view := (copy bytes scratch)
    moved := (transmute/deep bytes main)
    (println view)
  end
end
"#, "aliased");
}

#[test]
fn shallow_movement_rejects_a_short_lived_child_inside_an_owner() {
    let source = format!(r#"{MOVE_TYPES}
--@ packet packet
forward (consume x) =
  (transmute x main)
end
main =
  region scratch
    child := (new point 5)
    p := (new packet child)
    moved := (forward p)
  end
end
"#);
    assert_err(&source, "outlives destination");
}

#[test]
fn deep_move_cannot_break_an_alias_left_by_a_shallow_move() {
    let source = format!(r#"{MOVE_TYPES}
main =
  region scratch
    root := (new pair)
    saved := root.a
    other := (transmute root scratch)
    moved := (transmute/deep other main)
    (println "{{}}" saved.x)
  end
end
"#);
    assert_err(&source, "aliased");
}

#[test]
fn deep_move_cannot_break_a_closures_reference_to_a_cycle() {
    assert_err(r#"
type node =
  x i32
  next (option node)
end
main =
  region scratch
    mut p := (new node)
    p.next = (.some p)
    read := (fn = p.x end)
    moved := (transmute/deep p main)
    (println "{}" (read))
  end
end
"#, "aliased");
}

#[test]
fn deep_move_checks_external_references_when_the_caller_arena_may_be_main() {
    let source = format!(r#"{MOVE_TYPES}
main =
  child := (clone (point 7) main)
  p := (new pair child child)
  region destination
    result := (transmute/deep p destination)
    (println "{{}}" child.x)
  end
end
"#);
    assert_err(&source, "aliased");
}

#[test]
fn deep_move_into_a_callees_private_region_checks_caller_aliases() {
    let source = format!(r#"{MOVE_TYPES}
--@ pair void
discard (consume p) =
  region temp
    moved := (transmute/deep p temp)
  end
end
main =
  p := (new pair)
  alias := p.a
  (discard p)
  (println "{{}}" alias.x)
end
"#);
    assert_err(&source, "aliased");
}

#[test]
fn deep_move_allows_a_live_alias_to_a_retained_outer_child() {
    let source = format!(r#"{MOVE_TYPES}
main =
  region long
    older := (new point 7)
    region short
      p := (new pair older (new point 5))
      alias := p.a
      saved := (transmute/deep p long)
      (println "{{}} {{}}" alias.x saved.b.x)
    end
  end
end
"#);
    assert_ok(&source);
}

#[test]
fn a_shallow_slice_copy_keeps_the_backing_aliased() {
    for name in ["bytes", "view"] {
        let source = format!(r#"
main =
  region scratch
    bytes := (new []u8 "hello")
    view := (copy bytes scratch)
    moved := (transmute {name} main)
  end
end
"#);
        assert_err(&source, "aliased");
    }
}
