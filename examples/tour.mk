// first, this is a comment as you might have noticed

// then we have some constants

t = true
f = false

// the following line is type annotation
// it's only needed when you would like to hint the compiler with the type
// or when the compiler actually cannot resolve the type itself
--@ i32
zero/i32 = 0
--@ u8
zero/u8 = 0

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


// generally you get integers from 8 to 64 (both (u)nsigned and (i)signed)
// f32 and f64
// bool (true and false)
// and slices []T

// one can create a type (struct)
type student =
  name []u8
  age u8
end

// or an enum
enum study-type =
  full-time
  part-time
end

// or generic struct
type (pair t) =
  first t
  second t
end

// or union
union location =
  campus bool
  coords (pair i32)
end


// you can fully annotate the function by providing types one
// after another, the last type is the return type.
--@ []u64 u64
double-length slice =
  (as u64 (* (len slice) 2))
end

// or you can partially annotate by providing (name type) pair
// btw if you haven't noticed by that point, identifiers can you 
// almost any character since we're using s expressions for calls
--@ (s student)
student/location s loc =
  if (> s.age 20)
    // match lets you unpack unions and enum
    match loc
    .campus _ 
	  (pair 100 100)
	.coords c 
	  c
	end
  else
	(pair 0 0)
  end
end

// errors in the language are represented by
// (result t e) and null is absent so we can use
// (option t) instead
// see the option/result section later for examples


// memory is your responsibility.
// but regions in this language are the only allocation primitive.
// if you don't know what region (or arena) is, think of it as a bag.
// |......main......| <- and you throw everything you create in this bag
// and then when the scope of the particular region ends, everything in that 
// bag gets freed. that's right, you don't think when to delete/free/deallocate.
// and btw you can name your regions

some-random-func =
  region a
    // this is going to create an immutable variable s in the region a
	s := (new student (.name "Salty" .age 25))
	region b
	  // and this is thrown into region b
	  // careful there! you cannot reassign handles, meaning
	  // s = (new student ...) is not allowed
	  mut s2 := (new student)
	  s2.name = "Grandpa"
	  s2.age = 65
	  // do some work
	end // at this point s2 will get freed
  end // and here s will get freed
end

// if you have some temporary work you have to do 
// there is no need to create another region, one can use 
// subregion
// |......a......| <- that's your region
// |.........a.......| <- normally when you put stuff in there used memory grows
// but since there is no way to reclaim that memory, it just keeps growing
// and this is where subregion comes useful
// |.......a.....~~~~~scratch~~~~~| at the end of the scope, it's gets retracted
// |.......a.....=================| and you get empty space you can reuse now, 
// without additional growing
// or if you need only the result of some temporary calculations, you can use
// (escape value) to return that value from the subregion and place it into the
// original region
// |.......a.....some-value=======|
other-random-func =
  region a
    mut s := (new student)
	s.age = 18
	subregion scratch
	   // some temporary calculation
       temp := 0
       name := (new []u8 "Alpha")
	   s.name = (escape name) // escape retracts the subregion, and places it in the region
    end
	// temp variable is not available here
	s.name[3] = 'h' // totally cool with that
  end
end

// and it would create a lot of fragmentation if 
// somebody wanted to create let's say a linked list where
// nodes should ideally be freed or deleted at some point in time.
// such a structure would create "holes" in your bag of continuious memory.
// so marking a type "owning" let's the compiler know, you can allocate using 
// it's own storage. such type gets freed as it goes out of scope.

type (owning list) =
  head (option node)
  tail (option node)
end

type node =
  s student
  next (option node)
  prev (option node)
end

add-student l age name =
  using l // here we say "please, allocate using the l own storage
    s = (new student age name)
	mut n = (new node)
	n.s = s
  end // closing this block switches allocation back; `s` and `n` stay in scope

  match l.tail
  .none
    l.head = n
	l.tail = n
  .some tail
    tail.next = n
	n.prev = tail
	l.tail = n
  end
end

// you can also invalidate the handle
// it doesn't clear the memory, but it zeros it and marks
// it avaible for compaction (future works!)
// to insure it's safe to invalidate the handle, the compiler
// verifies if it has active aliases.
// you cannot do that from the function level, since you can pass practically anything
// so you can mark a parameter so that the compiler can tell it's safe to invalidate it
// here
--@ list void
delete-students (consume l) =
  match l.head
  .none
    (println "finished")
	(invalidate l)
  .some n
    (println n.s.name)
    match n.next
    .some next
      l.head = next
      next.prev = .none
    .none
      l.head = .none
      l.tail = .none
    end
	(delete-students l)
  end
end

// when you need to move a piece out of one region to another
// you can copy (or clone if the handle is nested)
// or you can transmute (or transmute/deep, again if nested)
--@ list student
pop-student l =
  match l.tail
  .none
    (new student (.name "" .age 0))
  .some last-node
    l.tail = last-node.prev
    match last-node.prev
    .some prev
      prev.next = .none
    .none
      l.head = .none
    end
    (clone last-node.s main) // here, i'm using main, but since all regions are named
    // you can use any name here.
  end
end

// ---------------------------------------------------------------------------
// operators, casts, and control flow
// ---------------------------------------------------------------------------

// arithmetic and comparisons are variadic calls; booleans use and/or/not.
// the tail expression is the function result; there is no `return` or `defer`.
--@ i32 i32 i32 i32
sum-three a b c =
  (+ a b c)
end

--@ i32 i32 i32
difference a b =
  (- a b)
end

--@ i32 i32 i32 i32
product-and-quotient a b c =
  (* (/ a b) c)
end

--@ i32 i32 bool
less-than a b =
  (< a b)
end

--@ bool bool bool
both a b =
  (and a b)
end

--@ bool bool bool
either a b =
  (or a b)
end

// `as` casts only between primitive scalar types.
--@ f32 i32
float-to-int x =
  (as i32 x)
end

--@ i32 f32
int-to-float x =
  (as f32 x)
end

--@ f32
decimal =
  (as f32 1.5)
end

// integer comparisons widen the smaller operand to the larger width.
--@ u8 i32 bool
byte-below byte limit =
  (< byte limit)
end

// `if` is an expression and yields the value of the chosen branch.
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

// `while` is the loop form; there is no `for`.
--@ i32 i32
countdown-sum n =
  mut i := n
  mut total := 0
  while (> i 0)
    total = (+ total i)
    i = (- i 1)
  end
  total
end

// ---------------------------------------------------------------------------
// slices, fixed arrays, and growable storage
// ---------------------------------------------------------------------------

// [N]T is a fixed-size array. Its length is part of the type; it supports
// `len`, indexing, slicing, and passing to []T parameters. It can be used
// anywhere: top-level values, locals, product fields, parameters, and returns.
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

// []T is a non-owning slice with `len`, indexing, and range slicing.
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
literal-numbers =
  (new []i32 [1 2 3])
end

--@ []u8
string-bytes =
  (new []u8 "Alpha")
end

--@ []u8 i32 u8
byte-at bytes i =
  bytes[i]
end

--@ []u8 i32 u8 u64
set-byte bytes i value =
  bytes[i] = value
  (len bytes)
end

--@ []u8 []u8
middle-bytes bytes =
  bytes[1:3]
end

// [..]T is the explicit growable slice type; []T is the plain slice view.
// `new [..]T` starts growable storage, and append mutates a mutable growable
// slice lvalue in place, reusing spare capacity or growing it.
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

// (table k v) is an owning associative table. Keys are scalars or []u8
// (compared by contents); values may be handle-bearing. `new` starts empty,
// lookup yields (option v), assignment inserts or updates, and len counts keys.
--@ []u8 i32
count-word word =
  mut counts := (new (table []u8 i32))
  n := counts[word] or 0
  counts[word] = (+ n 1)
  counts[word] or 0
end

// (table-entries t) snapshots a table into a slice of entries in insertion
// order. Each entry exposes .key and .value and the slice borrows t.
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

// `println` writes a []u8 slice plus a newline to stdout.
--@ []u8 void
print-bytes bytes =
  (println bytes)
end

// `print` writes without a newline; `format` returns a []u8. `{}` placeholders
// consume scalar arguments, and `{{` / `}}` escape literal braces.
--@ []u8 i32 []u8
format-label text count =
  (format "{}:{}" text count)
end

// `abs`, `min`, `max`, `clamp`, and `mod` take matching concrete numeric types.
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

--@ i32 void
show-builtins x =
  label := (format-label "abs" (abs x))
  (print "{} " label)
  (println "min={} max={} clamp={} mod={}"
    (min x 10) (max x 0) (clamp x 0 10) (mod x 3))
end

// ---------------------------------------------------------------------------
// product forms, generics, enums, unions, and match
// ---------------------------------------------------------------------------

// named field initializers only name the fields you want.
// omitted product fields default to blank values.
--@ u8 u8
partial-student age =
  s := (new student (.age age))
  s.age
end

// Scalars are values. Wrap one in a struct for shared mutable storage.
type counter =
  value i32
end

--@ counter
fresh-counter =
  (new counter 0)
end

// generic functions receive type arguments explicitly at the call site.
--@ (t type) (value t)
duplicate t value =
  (pair value value)
end

--@ i32 (pair i32)
duplicate-number x =
  (duplicate i32 x)
end

// enum variants are tags; every match arm is required.
--@ study-type i32
study-hours kind =
  match kind
  .full-time
    40
  .part-time
    20
  end
end

// unions carry payloads; match binds them and checks exhaustiveness.
--@ bool location
campus-location open =
  (.campus open)
end

--@ (pair i32) location
coords-location where =
  (.coords where)
end

// nested patterns and wildcard arms work together.
enum bracket =
  lbrace
  rbrace
end

union token =
  word []u8
  mark bracket
end

--@ study-type i32
full-time-only kind =
  match kind
  .full-time
    1
  _
    0
  end
end

--@ token u64
token-size tok =
  match tok
  .word bytes
    (len bytes)
  .mark .lbrace
    1
  .mark .rbrace
    1
  end
end

// ---------------------------------------------------------------------------
// options, results, and custom errors
// ---------------------------------------------------------------------------

// option represents absence; `or` supplies a fallback for `.none`.
--@ i32 (option i32)
positive-option x =
  if (> x 0)
    (.some x)
  else
    .none
  end
end

--@ (option i32) i32
option-value o =
  match o
  .some x
    x
  .none
    0
  end
end

--@ (option i32) i32
option-or-zero o =
  o or 0
end

// result carries success or an error payload; `or fail` propagates `.err`.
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
end

--@ (result i32 app-error) i32
result-or-zero result =
  match result
  .ok value
    value
  .err _
    0
  end
end

// a composite error union maps `or fail` payloads into matching variants.
union job-error =
  parse app-error
  range i32
end

--@ []u8 (result i32 job-error)
length-in-job bytes =
  n := (read-length bytes) or fail
  (.ok n)
end

// ---------------------------------------------------------------------------
// function handles and downward-only closures
// ---------------------------------------------------------------------------

// typed function handles never capture; pass state explicitly.
type i32-handler =
  fn i32 i32
end

--@ i32 i32
triple x =
  (* x 3)
end

--@ i32-handler i32 i32
apply-twice f x =
  (f (f x))
end

--@ i32 i32
call-handle x =
  (apply-twice triple x)
end

// closures may capture, but stay downward-only within the creating scope.
--@ i32 i32
scale-twice x =
  factor := 2
  scale := (fn y = (* y factor) end)
  (scale (scale x))
end

// ---------------------------------------------------------------------------
// copy, clone, transmute, escape, and consume
// ---------------------------------------------------------------------------

// copy makes a shallow copy of a plain value (no owning types).
type point =
  x i32
  y i32
end

--@ i32 i32 point
new-point x y =
  (point x y)
end

--@ i32 i32 point
copy-point x y =
  p := (point x y)
  (copy p main)
end

// owning types carry storage tied to their header and use `using` for it.
type (owning box) =
  items []i32
end

// transmute moves a unique value; transmute/deep moves nested handles too.
--@ box box
move-box (consume b) =
  (transmute b main)
end

--@ box box
move-box-deep (consume b) =
  (transmute/deep b main)
end

main =
  mut lst := (list .none .none)
  (add-student lst 20 "Salty")
  (add-student lst 25 "Grandpa")
  (add-student lst 30 "Someone Else")
  st := (pop-student lst)
  (println st.name)
  (delete-students lst)
end


