// monk language tour
//
// one file, every feature.
// sections are topic-ordered; the last section is the entry point.
//
// conventions:
//   - top-level immutable values are constants
//   - calls are parenthesized
//   - definitions are `name params = ... end`
//   - blocks close with bare `end`
//   - indentation is visual only; the parser never uses it for scope

app-name = "monk-tour"
max-depth = 128
default-count = 8
initial-points = 2

// ---------------------------------------------------------------------------
// 1. constants and comments
// ---------------------------------------------------------------------------
//
// top-level immutable values are constants.
// `//` is the only comment form. `--@` is an annotation, not a comment.

// ---------------------------------------------------------------------------
// 2. values and binders
// ---------------------------------------------------------------------------

--@ i32
answer =
    x := 42          // immutable binding; a new name, not a mutation
    alias := x       // second name for the same value; not a copy form
    mut i := 0       // mutable frame storage
    i = (+ alias 1)  // assignment to mut
    (+ x i)
end

// annotations also apply to local bindings inside blocks.
--@ i32
annotated-locals =
    --@ i32
    base := 10
    --@ i32
    mut total := base
    --@ i32
    next := (+ total 5)
    total = next
    total
end

// mutability is derived from assignment and belongs to bindings, not types.
// `new` allocates; `mut` on the binder controls mutability. an immutable
// binding cannot become mutable; a mutable binding can be aliased as
// immutable. signatures never carry mutability.

// []T is a built-in non-owning slice: a handle plus a length.
// source uses `(len s)`, `s[i]`, and `s[a:b]`; the fields are not exposed.
// `[]T` is the slice type. `(new []T)` is an empty slice; `(new []T n)`
// allocates n elements; `(new []T [v ...])` initializes from a value list.
// text is []u8.
--@ []u8
sample-bytes =
    mut bytes := (new []u8 4)
    bytes[0] = 'm'
    bytes[1] = 'o'
    bytes[2] = 'n'
    bytes[3] = 'k'
    bytes
end

--@ bool
truth =
    yes := true
    no := false
    (and yes (not no))
end

--@ u8
first-byte =
    bytes := (sample-bytes)
    bytes[0]
end

--@ u64
sample-length =
    (len (sample-bytes))
end

--@ []u8
middle-bytes =
    bytes := (sample-bytes)
    bytes[1:3]
end

// slice literals can initialize from a value list or string.
--@ []u8
literal-bytes =
    (new []u8 ['m' 'o' 'n' 'k'])
end

--@ []i32
literal-numbers =
    (new []i32 [1 2 3])
end

--@ []u8
string-bytes =
    (new []u8 "Alpha")
end

// fixed-size arrays are written [N]T. the length is part of the type and is
// checked against the initializer. fixed arrays support len, indexing,
// slicing, and passing to []T parameters, and can appear anywhere: top-level
// values, locals, product fields, parameters, and return types.
--@ [4]i32
fixed-numbers = [10 20 30 40]

--@ [2][]u8
fixed-words = ["hi" "yo"]

--@ [4]i32
blank-fixed = ([4]i32)

--@ [2]i32
fresh-fixed = ([2]i32 [7 8])

--@ [4]i32 u64
fixed-length nums =
    (len nums)
end

--@ i32 [4]i32
filled-fixed value =
    [value (+ value 1) (+ value 2) (+ value 3)]
end

type fixed-buffer =
    values [4]i32
end

--@ u64
local-fixed-count =
    --@ [4]i32
    local := [10 20 30 40]
    buffer := (new fixed-buffer (.values [10 20 30 40]))
    (+ (fixed-length local) (fixed-length buffer.values))
end

// [..]T is the explicit growable slice type. `new [..]T [v ...]` seeds
// growable storage, and append mutates a mutable growable lvalue in place.
--@ i32 [..]i32
seed-growable value =
    (new [..]i32 [value (+ value 1)])
end

// growable slices can also be product fields.
type i32-row =
    cells [..]i32
end

--@ i32 i32-row
grow-row count =
    mut row := (new i32-row)
    row.cells = (new [..]i32 0)
    (append row.cells count)
    row
end

--@ i32 []i32
append-numbers count =
    --@ [..]i32
    mut numbers := (new [..]i32 0)
    mut i := 0
    while (< i count)
        (append numbers (* i 10))
        i = (+ i 1)
    end
    numbers
end

// map applies a function to every element, returning a new slice.
--@ []i32 []i32
double-all numbers =
    (map (fn x = (* x 2) end) numbers)
end

// (table k v) is an owning associative table. keys are scalars or []u8
// (compared by contents); lookup yields (option v), assignment inserts or
// updates, and len counts keys.
--@ []u8 i32
count-word word =
    mut counts := (new (table []u8 i32))
    n := counts[word] or 0
    counts[word] = (+ n 1)
    counts[word] or 0
end

// table-entries snapshots a table into a slice of .key/.value entries in
// insertion order; the slice borrows the table.
--@ i32 i32
first-table-value n =
    mut t := (new (table i32 i32))
    t[1] = n
    t[2] = (+ n 1)
    entries := (table-entries t)
    if (= (len entries) 2)
        entries[0].value
    else
        0
    end
end

// ---------------------------------------------------------------------------
// 3. types
// ---------------------------------------------------------------------------

// a product type. construction is positional by field order.
type point =
    x i32
    y i32
end

--@ i32 i32 point
point-new x y =
    (point x y)
end

--@ point i32
point-x p =
    p.x
end

// named field initializers only name the fields you want; omitted product
// fields default to blank values.
--@ i32 i32
partial-point y =
    p := (new point (.y y))
    p.y
end

// Scalars are values. Wrap one in a struct for shared mutable storage.
type counter =
  value i32
end

--@ counter
fresh-counter =
  (new counter 0)
end

// generics use type application in parentheses.
type (pair a b) =
    first a
    second b
end

--@ i32 i32 (pair i32 i32)
pair-new a b =
    (pair a b)
end

// ownership is declared in the type head, not inferred from fields.
// the header is movable; the storage is a separate region tied to the header.
// `points` is a user-defined owning type.
type (owning points) =
    values []point
end

// owning types can be generic too.
type (owning map k v) =
    keys []k
    values []v
end

// a union is a tagged sum. match snapshots the value.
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
    group []shape
end

// an enum is a tag-only sum. all matches must be exhaustive.
enum color =
    red
    green
    blue
end

--@ color
favorite-color =
    .blue
end

// nested patterns: a punct variant holds another union.
enum punctuation =
    lbrace
    rbrace
end

union token =
    word []u8
    punct punctuation
end

// ---------------------------------------------------------------------------
// 4. functions and annotations
// ---------------------------------------------------------------------------

--@ i32 i32 i32
add a b =
    (+ a b)
end

// `as` casts between primitive scalars. the source type must be known.
--@ f32 i32
truncate x =
    (as i32 x)
end

// `print` writes without a newline; `format` returns []u8. `{}` placeholders
// consume scalar arguments, and `{{` / `}}` escape literal braces.
--@ []u8 i32 []u8
format-label text count =
    (format "{}:{}" text count)
end

// abs, min, max, clamp, and mod require matching concrete numeric types.
--@ i32 i32
absolute-value x =
    (abs x)
end

--@ i32 i32 i32
minimum a b =
    (min a b)
end

--@ i32 i32 i32
maximum a b =
    (max a b)
end

--@ i32 i32 i32 i32
clamped value low high =
    (clamp value low high)
end

--@ i32 i32 i32
remainder a b =
    (mod a b)
end

--@ []u8 void
print-bytes bytes =
    (println bytes)
end

--@ i32 void
show-builtins x =
    label := (format-label "abs" (abs x))
    (print "{} " label)
    (println "min={} max={} clamp={} mod={}"
        (min x 10) (max x 0) (clamp x 0 10) (mod x 3))
end

// full positional annotation: parameter types in order, then return type.
--@ []u8 i32 u8
byte-at bytes index =
    bytes[index]
end

// partial annotation: only the parameter that cannot be inferred.
--@ (count i32)
count-or-default count =
    if (= count 0)
        default-count
    else
        count
    end
end

// generic function: `t` is an ordinary parameter marked with the partial
// annotation shape `(param type)`. `type` is a compile-time kind, not a
// runtime value type; `t` is monomorphized, not a runtime value. the
// annotation `(value t)` gives the value parameter type `t`.
--@ (t type) (value t)
pair-duplicate t value =
    (pair value value)
end

// calls name a type in each type-kind parameter position:
// `(pair-duplicate i32 x)`. type arguments are explicit, not inferred.
--@ i32 (pair i32 i32)
duplicate-number x =
    (pair-duplicate i32 x)
end

// `consume` is a callee parameter contract, written on the parameter.
// the caller writes a plain call. the callee ends the parameter's life.
// `invalidate` ends the value; the region releases its storage at scope end.
// it is not drop.
--@ points void
release-points (consume p) =
    (invalidate p)
end

// no `return`, no `defer`; the tail expression is the result.
--@ i32 i32
absolute n =
    if (< n 0)
        (- 0 n)
    else
        n
    end
end

// ---------------------------------------------------------------------------
// 5. control flow
// ---------------------------------------------------------------------------

--@ i32 i32
count-down n =
    mut i := n
    mut total := 0
    while (> i 0)
        total = (+ total i)
        i = (- i 1)
    end
    total
end

// `if` is an expression; every branch yields a value.
--@ i32 i32 i32
max-of a b =
    if (> a b)
        a
    else
        b
    end
end

// `else if` chains are one conditional expression.
--@ i32 []u8
sign-name n =
    if (> n 0)
        "positive"
    else if (< n 0)
        "negative"
    else
        "zero"
    end
end

// no `for ... in`; use `while`.
--@ []u8 u8
last-byte bytes =
    mut i := 0
    mut last := 0
    while (< i (len bytes))
        last = bytes[i]
        i = (+ i 1)
    end
    last
end

// ---------------------------------------------------------------------------
// 6. sum types and match
// ---------------------------------------------------------------------------

--@ i32 shape
make-circle radius =
    .circle (circle radius)
end

// match is an expression and must be exhaustive. arms start with a
// leading `.variant`; `end` closes the match. indentation is formatting only.
--@ shape []u8
shape-name s =
    match s
    .circle
        "circle"
    .rect
        "rect"
    .group
        "group"
    end
end

// all matches are exhaustive, enum and union alike.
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

// nested pattern: `.punct .lbrace`
--@ token bool
opens-brace tok =
    match tok
    .word
        false
    .punct .lbrace
        true
    .punct .rbrace
        false
    end
end

// union match snapshots the value; the original is not consumed.
--@ shape shape
identity-shape s =
    match s
    .circle
        s
    .rect
        s
    .group
        s
    end
end

// ---------------------------------------------------------------------------
// 7. option, result, and custom errors
// ---------------------------------------------------------------------------
//
// there is no null. absence is `(option t)`; failure is `(result t e)`.
// built in and generic:
//
// union (option t) =
//     none
//     some t
// end
//
// union (result t e) =
//     ok t
//     err e
// end
//
// no `try` block. on an option, `option-value or fallback` provides a
// default on `none`. boolean logical or is `(or a b)`.
// on a result, use `value or fail` or `match`; there is no result
// `or <expr>`.

// integer comparisons widen the smaller type to the larger one:
// bytes[i] is u8 and byte is i32, so the comparison is checked at i32.
--@ []u8 i32 (option i32)
find-index bytes byte =
    mut i := 0
    mut found := false
    mut result := 0
    while (and (not found) (< i (len bytes)))
        if (= bytes[i] byte)
            result = i
            found = true
        else
            i = (+ i 1)
        end
    end
    if found
        (.some result)
    else
        .none
    end
end

// `or` fallback: one expression, no block, no binder.
--@ []u8 i32 i32
index-or-zero bytes byte =
    (find-index bytes byte) or 0
end

--@ []u8 i32 []u8
describe-index bytes byte =
    match (find-index bytes byte)
    .some i
        "found"
    .none
        "missing"
    end
end

enum parse-error-kind =
    unexpected-token
    unexpected-eof
end

type location =
    line i32
    column i32
end

type parse-error =
    kind parse-error-kind
    where location
end

enum input-error-kind =
    missing
    malformed
end

type input-error =
    kind input-error-kind
    code i32
end

// a function that combines layers declares its own error union.
union load-error =
    input input-error
    parse parse-error
end

--@ parse-error-kind []u8
parse-error-message kind =
    match kind
    .unexpected-token
        "unexpected token"
    .unexpected-eof
        "unexpected end of input"
    end
end

--@ load-error []u8
load-error-message e =
    match e
    .input
        "input error"
    .parse pe
        (parse-error-message pe.kind)
    end
end

--@ load-error i32
load-error-code e =
    match e
    .input ie
        ie.code
    .parse pe
        0
    end
end

--@ []u8 (result i32 parse-error)
parse-int bytes =
    if (= (len bytes) 0)
        .err (parse-error .unexpected-eof (location 0 0))
    else
        .ok 0
    end
end

--@ []u8 (result i32 input-error)
read-count bytes =
    if (= (len bytes) 0)
        .err (input-error .missing 0)
    else
        .ok 0
    end
end

// match is where a result's error payload is named.
--@ (result i32 parse-error) []u8
describe-parse r =
    match r
    .ok
        "ok"
    .err e
        (parse-error-message e.kind)
    end
end

// `or fail` propagates the failure. the compiler tags it into the
// function's error union:
//   input-error -> .input
//   parse-error -> .parse
// if the function's error type is the same, it propagates unchanged.
--@ []u8 (result i32 load-error)
parse-number bytes =
    count := (read-count bytes) or fail
    value := (parse-int bytes) or fail
    .ok (+ count value)
end

// error payloads follow normal lifetime rules. there is no automatic escape.
// allocate an owning error payload where it must live, or escape it explicitly.

// ---------------------------------------------------------------------------
// 8. regions and ownership
// ---------------------------------------------------------------------------
//
// no raw pointers: values use compiler-managed handles with bounds checks.
// no region parameters and no loose region variables. storage is selected
// through `using owner` or through an owning value's constructor.
// `using p` is correct. `using points` is a type name and is invalid.
// allocation follows the nearest open region, subregion, or using block.
// close the block to return to the outer target.

// the root region is `main`, opened at entry. it is the default allocation
// target. other regions are named; you cannot switch to a region with no name.
region-demo =
    region local
        mut bytes := (new []u8 4)
        bytes[0] = 's'
    end
end

// an owning value's header lives in the current region. its storage is a
// separate region tied to the header. `using p` selects the points storage.
--@ (count i32)
points-new count =
    mut p := (new points)
    using p
        p.values = (new []point count)
    end
    p
end

// a subregion is scratch space. `escape` moves the owning header to the
// parent and retracts the rest. the storage survives because it belongs
// to the header, not to the subregion. escape is a context pop: it yields
// the handle in the parent context and code after it runs there, so the
// subregion can return it.
--@ i32 points
make-escaped-points count =
    subregion scratch
        p := (points-new count)
        (escape p)
    end
end

// if two results must survive, pack them into one owning value and
// escape once. one escape per subregion.

// ---------------------------------------------------------------------------
// 9. bamm movement forms
// ---------------------------------------------------------------------------
//
// copy, clone, transmute, and transmute/deep take the source first and the
// destination region last. they are special forms, not user-definable
// functions.

// copy: shallow copy. owning types are rejected. handle-bearing types are
// accepted only when the compiler can prove the source storage outlives the
// destination region; otherwise it fails and suggests clone.
--@ point point
copy-point p =
    (copy p main)
end

// clone: always deep, into the named region.
--@ points points
clone-points p =
    (clone p main)
end

// transmute: shallow move into the named region; the source alias dies.
--@ points points
move-points (consume src) =
    (transmute src main)
end

// transmute/deep: follow handles and move the full owning graph.
--@ points points
move-points-deep (consume src) =
    (transmute/deep src main)
end

// consume: callee parameter contract. call sites stay plain.
// the callee must end the parameter's life on every path.
// invalidate ends the value and anything held through its handle. it is not
// drop; the region releases its storage at scope end.
--@ points points void
absorb out (consume src) =
    out.values[0] = src.values[0]
    (invalidate src)
end

// escape is shown in make-escaped-points. escape moves only the header.
// one escape per subregion.

// local uniqueness: transmute and invalidate require the target to be the
// only live handle. a `consume` parameter grants that right to the callee.
// when uniqueness cannot be proved, they are compile errors; overwrite fields
// instead (slot recycling). there is no `unsafe` escape hatch.

// ---------------------------------------------------------------------------
// 10. function handles and downward-only closures
// ---------------------------------------------------------------------------

// a typed function handle has no captures. state is passed explicitly.
type i32-handler =
    fn i32 i32
end

--@ i32 i32
double x =
    (* x 2)
end

// a named function matches the handle type.
--@ i32-handler i32 i32
apply-twice f x =
    (f (f x))
end

--@ i32 i32
scale-four x =
    (apply-twice double x)
end

// a closure may capture, but it is downward-only: it cannot outlive the
// scope that created it, and it cannot be stored in a typed function handle.
// no lifetime annotations are needed.
--@ i32 i32
scale-twice x =
    factor := 2
    scale := (fn y = (* y factor) end)
    (scale (scale x))
end

// a function stored in a typed handle cannot store a handle parameter into
// another handle parameter. it may mutate data through its parameters and
// mutate value types and scalars.
// a typed handle for a writer: the state is an explicit parameter.
type write-handler =
    fn []u8 []u8 void
end

--@ []u8 []u8 void
write-bytes out bytes =
    mut i := 0
    while (and (< i (len bytes)) (< i (len out)))
        out[i] = bytes[i]
        i = (+ i 1)
    end
end

--@ write-handler []u8 void
greet handler out =
    (handler out "hello, monk\n")
end

// a named function matches the handle type at the call.
--@ []u8 void
write-greeting out =
    (greet write-bytes out)
end

// ---------------------------------------------------------------------------
// 11. entry point
// ---------------------------------------------------------------------------

// the root region `main` is opened here and is the default allocation target.
main =
    mut p := (points-new initial-points)
    p.values[0] = (point 1 2)
    p.values[1] = (point 3 4)
    (release-points p)
end
