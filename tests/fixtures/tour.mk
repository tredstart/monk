// monk language tour
//
// one file, every feature.
// sections are topic-ordered; the last section is the entry point.
//
// conventions:
//   - modules are files; import binds the module name
//   - top-level immutable values are constants
//   - calls are parenthesized
//   - definitions are `name params = ... end`
//   - blocks close with bare `end`
//   - indentation is visual only; the parser never uses it for scope

import core/io

app-name = "monk-tour"
max-depth = 128
initial-capacity = 8

// ---------------------------------------------------------------------------
// 1. modules, constants, comments
// ---------------------------------------------------------------------------
//
// `import core/io` binds `io`.
// a module is a file. top-level immutable values are constants.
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

// mutability is derived from assignment and belongs to bindings, not types.
// `new` allocates; `mut` on the binder controls mutability. an immutable
// binding cannot become mutable; a mutable binding can be aliased as
// immutable. signatures never carry mutability.

// []T is a built-in non-owning slice: a handle plus a length.
// source uses `(len s)`, `s[i]`, and `s[a:b]`; the fields are not exposed.
// `(new T n)` allocates an array of n values; the binder is a []T.
--@ []u8
sample-bytes =
    mut bytes := (new u8 4)
    bytes[0] = 'm'
    bytes[1] = 'o'
    bytes[2] = 'n'
    bytes[3] = 'k'
    bytes
end

// string is a built-in owning type; it is not a slice.
//   type (owning string) =
//       bytes []u8
//   end
// `(copy-bytes dest src)` copies every byte of src; dest must be at least as long.
--@ []u8 string
string-copy bytes =
    mut s := (new string)
    using s
        s.bytes = (new u8 (len bytes))
        (copy-bytes s.bytes bytes)
    end
    s
end

--@ string
sample-string =
    (string-copy "monk")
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

--@ i32
sample-length =
    (len (sample-bytes))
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
// the header is movable; the storage is a separate arena tied to the header.
// `points` is a user-defined owning type. `(buffer t)` is the built-in
// owning dynamic array, shown in section 8.

// an owning value may keep data in an external arena that cannot outlive it.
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

// full positional annotation: parameter types in order, then return type.
--@ string i32 void
print-name name count =
    mut i := 0
    while (< i count)
        (io.write io.stdout name.bytes)
        i = (+ i 1)
    end
end

// partial annotation: only the parameter that cannot be inferred.
--@ (capacity i32)
capacity-or-default capacity =
    if (= capacity 0)
        initial-capacity
    else
        capacity
    end
end

// generic function: `b` is an ordinary parameter marked with the partial
// annotation shape `(param type)`. `type` is a compile-time kind, not a
// runtime value type; `b` is monomorphized, not a runtime value. the head
// binder plus a type-position use such as `(buffer b)` establishes the type
// parameter; the annotation is optional when that kind is inferable.
--@ (b type)
map-slice b items f =
    out := (new (buffer b) (len items))
    mut i := 0
    while (< i (len items))
        (push out (f items[i]))
        i = (+ i 1)
    end
    out
end

// calls name a type in each type-kind parameter position:
// `(map-slice i32 nums double)`. type arguments are explicit, not inferred.
// a function declares only the type parameters whose types its body names.

// `consume` is a callee parameter contract, written on the parameter.
// the caller writes a plain call. the callee ends the parameter's life.
// `invalidate` marks memory free to compact; it is not drop.
--@ string void
release-string (consume s) =
    (invalidate s)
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
// no `try` block. on an option, `or <expr>` provides a default on `none`.
// on a result, use `or fail` or `match`; there is no result `or <expr>`.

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

enum io-error-kind =
    not-found
    read-failed
end

type io-error =
    kind io-error-kind
    code i32
end

// a function that combines layers declares its own error union.
union load-error =
    io io-error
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
    .io
        "io error"
    .parse pe
        (parse-error-message pe.kind)
    end
end

--@ load-error i32
load-error-code e =
    match e
    .io ioe
        ioe.code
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
//   io-error    -> .io
//   parse-error -> .parse
// if the function's error type is the same, it propagates unchanged.
--@ string (result i32 load-error)
parse-number path =
    source := (io.read-file path) or fail
    value := (parse-int source.bytes) or fail
    .ok value
end

// error payloads follow normal lifetime rules. there is no automatic escape.
// allocate an owning error payload where it must live, or escape it explicitly.

// ---------------------------------------------------------------------------
// 8. arenas and ownership
// ---------------------------------------------------------------------------
//
// no raw pointers: values use compiler-managed handles with bounds checks.
// no arena parameters and no loose arena variables. storage is selected
// through `using owner` or through an owning value's constructor.
// `using p` is correct. `using points` is a type name and is invalid.
// allocation follows the nearest open arena, subarena, or using block.
// close the block to return to the outer target.

// the root arena is `main`, opened at entry. it is the default allocation
// target. other arenas are named; you cannot switch to an arena with no name.
arena-demo =
    arena local
        mut bytes := (new u8 4)
        bytes[0] = 's'
    end
end

// pinning is a marker on the arena, not a verb. the pinned arena's storage
// address is stable for FFI or hardware buffers.
pinned-demo =
    arena (pinned shared)
        mut bytes := (new u8 64)
        bytes[0] = 'p'
    end
end

// `(buffer t)` is the built-in owning dynamic array. it owns its storage.
// `(new (buffer t) capacity)` starts empty with that capacity.
--@ i32 (buffer u8)
make-buffer capacity =
    (new (buffer u8) capacity)
end

// `(append buf bytes)` appends every element of a slice.
// `(push buf value)` appends one element. `(reserve buf n)` ensures room.
// growth is automatic; there is no `..` spread.
--@ (buffer u8)
sample-buffer =
    buf := (make-buffer initial-capacity)
    (append buf "monk")
    (push buf '!')
    (reserve buf 32)
    middle := buf[1:3]
    (push buf buf[0])
    (push buf middle[0])
    buf
end

// `(len b)` and `(cap b)` report length and capacity; `b[i]` indexes.
// `b[a:b]` is a non-owning slice (`buf[1:3]` above; `b[:]` in absorb).
--@ (buffer u8) (pair i32 i32)
buffer-shape b =
    (pair (len b) (cap b))
end

// an owning value's header lives in the current arena. its storage is a
// separate arena tied to the header. `using p` selects the points storage.
--@ (count i32)
points-new count =
    mut p := (new points)
    using p
        p.values = (new point count)
    end
    p
end

// a subarena is scratch space. `escape` moves the owning header to the
// parent and retracts the rest. the storage survives because it belongs
// to the header, not to the subarena. escape is a context pop: it yields
// the handle in the parent context and code after it runs there, so the
// subarena can return it.
--@ i32 (buffer u8)
make-escaped-buffer capacity =
    subarena scratch
        buf := (make-buffer capacity)
        (append buf "escaped")
        (escape buf)
    end
end

// if two results must survive, pack them into one owning value and
// escape once. one escape per subarena.

// ---------------------------------------------------------------------------
// 9. bamm movement forms
// ---------------------------------------------------------------------------
//
// copy, clone, transmute, and transmute/deep take the source first and the
// destination arena last. they are special forms, not user-definable
// functions.

// copy: shallow copy. owning types are rejected. handle-bearing types are
// accepted only when the compiler can prove the source storage outlives the
// destination arena; otherwise it fails and suggests clone.
--@ point point
copy-point p =
    (copy p main)
end

// clone: always deep, into the named arena.
--@ (buffer u8) (buffer u8)
clone-buffer buf =
    (clone buf main)
end

--@ points points
clone-points p =
    (clone p main)
end

// transmute: shallow move into the named arena; the source alias dies.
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
// invalidate ends the value and anything held through its handle, marking it
// free to compact; it is not drop. scope end still releases the arena.
--@ (buffer u8) (buffer u8) void
absorb out (consume src) =
    (append out src[:])
    (invalidate src)
end

// escape is shown in make-escaped-buffer. escape moves only the header.
// one escape per subarena.

// pinning is an arena marker, shown in section 8.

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

// the type argument in the call selects the monomorphization.
--@ []i32 (buffer i32)
map-double nums =
    (map-slice i32 nums double)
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
    fn (buffer u8) []u8 void
end

--@ (buffer u8) []u8 void
write-buffer out bytes =
    (append out bytes)
end

--@ write-handler (buffer u8) void
greet handler out =
    (handler out "hello, monk\n")
end

// a named function matches the handle type at the call.
--@ (buffer u8) void
write-greeting out =
    (greet write-buffer out)
end

// ---------------------------------------------------------------------------
// 11. entry point
// ---------------------------------------------------------------------------

// the root arena `main` is opened here and is the default allocation target.
main =
    greeting := (string-copy "monk")
    (print-name greeting 1)
    (io.write io.stdout "\n")
    (release-string greeting)
end

