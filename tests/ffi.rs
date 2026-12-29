use monk::{check, load_file, lower, parse};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "monk-ffi-{}-{}-{}",
        std::process::id(),
        id,
        name
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(dir: &Path, name: &str, source: &str) {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, source).unwrap();
}

fn check_messages(src: &str) -> Vec<String> {
    let program = parse(src).unwrap();
    check(&program)
        .into_iter()
        .map(|error| error.message)
        .collect()
}

fn run_checked(command: &mut Command) {
    let status = command.status().unwrap();
    assert!(status.success(), "{command:?} failed with {status}");
}

#[test]
fn enforces_ffi_signature_and_pointer_boundaries() {
    let errors = check_messages(
        r#"
--@ ptr u64
extern c-strlen s = "strlen"

--@ []u8 u64
length text =
    (c-strlen (cstr text))
end
"#,
    );
    assert!(errors.is_empty(), "expected no errors, got {errors:?}");

    let errors = check_messages(
        r#"
--@ []u8 void
extern bad s = "bad"
"#,
    );
    assert!(
        errors.iter().any(|error| error.contains("not C ABI compatible")),
        "expected slice extern ABI error, got {errors:?}"
    );

    let errors = check_messages(
        r#"
type empty =
end

--@ empty void
extern bad v = "bad"
"#,
    );
    assert!(
        errors.iter().any(|error| error.contains("not C ABI compatible")),
        "expected empty product ABI error, got {errors:?}"
    );

    let errors = check_messages(
        r#"
type (wrap t) =
    value t
end

--@ (wrap ptr) void
extern bad w = "bad"
"#,
    );
    assert!(
        errors.iter().any(|error| error.contains("not C ABI compatible")),
        "expected nested ptr ABI error, got {errors:?}"
    );

    let errors = check_messages(
        r#"
type (owning box) =
    value i32
end

--@ box void
extern bad b = "bad"
"#,
    );
    assert!(
        errors.iter().any(|error| error.contains("not C ABI compatible")),
        "expected owning product ABI error, got {errors:?}"
    );

    let errors = check_messages(
        r#"
--@ (table i32 i32) void
extern bad-table t = "bad"
"#,
    );
    assert!(
        errors
            .iter()
            .any(|error| error.contains("not C ABI compatible")),
        "expected table extern ABI error, got {errors:?}"
    );

    let errors = check_messages(
        r#"
--@ ptr
extern c-make = "make"

--@ ptr
leak =
    p := (c-make)
    q := p
    q
end
"#,
    );
    assert!(
        errors
            .iter()
            .any(|error| error.contains("cannot use `ptr` in its signature")),
        "expected exported ptr signature error, got {errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|error| error.contains("`ptr` values cannot be aliased")),
        "expected aliased ptr error, got {errors:?}"
    );

    let errors = check_messages(
        r#"
f =
    (cstr "no extern here")
end
"#,
    );
    assert!(
        errors
            .iter()
            .any(|error| error.contains("only allowed in a module that declares extern")),
        "expected cstr module restriction, got {errors:?}"
    );
}

#[test]
fn checks_and_lowers_module_ffi_qualification() {
    let dir = temp_dir("lower");
    write(
        &dir,
        "cffi.mk",
        r#"
type point =
    x i32
    y i32
end

--@ i32 i32 point
extern c-make-point x y = "make_point"

--@ point i32
extern c-sum-point p = "sum_point"

--@ ptr u64
extern c-strlen s = "strlen"

--@ i32 i32 point
make-point x y =
    (c-make-point x y)
end

--@ point i32
sum-point p =
    (c-sum-point p)
end

--@ []u8 u64
length text =
    (c-strlen (cstr text))
end
"#,
    );
    write(
        &dir,
        "main.mk",
        r#"
c = import "cffi"

main =
    p := (c.make-point 4 5)
    n := (c.length "hello")
    if (= (+ (c.sum-point p) (as i32 n)) 14)
        (println "ok")
    else
        (println "bad")
    end
end
"#,
    );
    let program = load_file(&dir.join("main.mk")).unwrap();
    let errors = check(&program);
    assert!(errors.is_empty(), "expected no errors, got {errors:?}");
    let checked = monk::check_typed(&program).unwrap();
    let qbe = lower(&program, &checked).unwrap();
    assert!(qbe.contains("type :m_n_cffi_2Epoint = { w, w }"), "{qbe}");
    assert!(qbe.contains("call $make_point"), "{qbe}");
    assert!(qbe.contains("call $sum_point"), "{qbe}");
    assert!(qbe.contains("call $bamm_slice_cstr"), "{qbe}");
    assert!(!qbe.contains("call $c-make-point"), "{qbe}");

    write(
        &dir,
        "leak.mk",
        r#"
c = import "cffi"

bad =
    p := (c.c-make-point 1 2)
    p
end
"#,
    );
    let program = load_file(&dir.join("leak.mk")).unwrap();
    let errors = check(&program);
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("unknown function")
                || error.message.contains("not found")),
        "expected private extern not to be callable through module, got {errors:?}"
    );

    write(
        &dir,
        "cstr.mk",
        r#"
main =
    p := (cstr "no ffi module")
    0
end
"#,
    );
    let program = load_file(&dir.join("cstr.mk")).unwrap();
    let errors = check(&program);
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("only allowed in a module")),
        "expected cstr restriction, got {errors:?}"
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn runs_extern_abi_and_ffi_copy_end_to_end() {
    let dir = temp_dir("exec");
    write(
        &dir,
        "fixture.c",
        r#"
#include <stdint.h>
#include <stdbool.h>

typedef struct { int x; int y; } point;
typedef struct { int8_t a; uint16_t b; } inner;
typedef struct { int32_t n; inner in; double d; float f; bool flag; uint8_t tail; } outer;
typedef struct { int32_t n; double d; } dbl;

point test_make_point(int x, int y) { point p = {x, y}; return p; }
int test_sum_point(point p) { return p.x + p.y; }
inner test_make_inner(int8_t a, uint16_t b) { inner v = {a, b}; return v; }
outer test_make_outer(int32_t n, inner in, double d, float f, bool flag, uint8_t tail) {
    outer o; o.n = n; o.in = in; o.d = d; o.f = f; o.flag = flag; o.tail = tail; return o;
}
bool test_check_outer(outer o) {
    return o.n == 123 && o.in.a == -7 && o.in.b == 65000 && o.d == 3.5 && o.f == 1.25 && o.flag && o.tail == 200;
}
dbl test_make_dbl(int32_t n, double d) { dbl v = {n, d}; return v; }
double test_sum_dbl(dbl v) { return (double)v.n + v.d; }
bool test_not_bool(bool b) { return !b; }
int8_t test_sub_i8(int8_t a, int8_t b) { return (int8_t)(a - b); }
uint16_t test_add_u16(uint16_t a, uint16_t b) { return (uint16_t)(a + b); }
int64_t test_sub_i64(int64_t a, int64_t b) { return a - b; }
float test_mul_f32(float a, float b) { return a * b; }
int test_ptr_null(void *p) { return p == 0 ? 1 : 0; }
void *test_ptr_identity(void *p) { return p; }
const void *test_const_bytes(void) { return "ffi"; }
"#,
    );
    run_checked(
        Command::new("cc")
            .current_dir(&dir)
            .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-c", "fixture.c", "-o", "fixture.o"]),
    );
    run_checked(
        Command::new("ar")
            .current_dir(&dir)
            .args(["rcs", "libfixture.a", "fixture.o"]),
    );
    write(
        &dir,
        "cffi.mk",
        r#"
type point =
    x i32
    y i32
end

type inner =
    a i8
    b u16
end

type outer =
    n i32
    in inner
    d f64
    f f32
    flag bool
    tail u8
end

type dbl =
    n i32
    d f64
end

--@ i32 i32 point
extern c-make-point x y = "test_make_point"
--@ point i32
extern c-sum-point p = "test_sum_point"
--@ i8 u16 inner
extern c-make-inner a b = "test_make_inner"
--@ i32 inner f64 f32 bool u8 outer
extern c-make-outer n i d f flag tail = "test_make_outer"
--@ outer bool
extern c-check-outer o = "test_check_outer"
--@ i32 f64 dbl
extern c-make-dbl n d = "test_make_dbl"
--@ dbl f64
extern c-sum-dbl v = "test_sum_dbl"
--@ bool bool
extern c-not-bool b = "test_not_bool"
--@ i8 i8 i8
extern c-sub-i8 a b = "test_sub_i8"
--@ u16 u16 u16
extern c-add-u16 a b = "test_add_u16"
--@ i64 i64 i64
extern c-sub-i64 a b = "test_sub_i64"
--@ f32 f32 f32
extern c-mul-f32 a b = "test_mul_f32"
--@ ptr i32
extern c-ptr-null p = "test_ptr_null"
--@ ptr ptr
extern c-ptr-identity p = "test_ptr_identity"
--@ ptr
extern c-const-bytes = "test_const_bytes"

--@ i32 i32 point
make-point x y = (c-make-point x y) end
--@ point i32
sum-point p = (c-sum-point p) end
--@ i8 u16 inner
make-inner a b = (c-make-inner a b) end
--@ i32 inner f64 f32 bool u8 outer
make-outer n i d f flag tail = (c-make-outer n i d f flag tail) end
--@ outer bool
check-outer o = (c-check-outer o) end
--@ i32 f64 dbl
make-dbl n d = (c-make-dbl n d) end
--@ dbl f64
sum-dbl v = (c-sum-dbl v) end
--@ bool bool
not-bool b = (c-not-bool b) end
--@ i8 i8 i8
sub-i8 a b = (c-sub-i8 a b) end
--@ u16 u16 u16
add-u16 a b = (c-add-u16 a b) end
--@ i64 i64 i64
sub-i64 a b = (c-sub-i64 a b) end
--@ f32 f32 f32
mul-f32 a b = (c-mul-f32 a b) end
--@ []u8 bool
cstr-nonnull text =
    p := (cstr text)
    (= (c-ptr-null p) 0)
end
--@ []u8 bool
cstr-roundtrip text =
    p := (cstr text)
    q := (c-ptr-identity p)
    (= (c-ptr-null q) 0)
end
--@ []u8 u64 []u8
copy-prefix text n =
    p := (cstr text)
    (ffi-copy p n)
end
--@ []u8
copy-const =
    p := (c-const-bytes)
    (ffi-copy p 3)
end
"#,
    );
    write(
        &dir,
        "main.mk",
        r#"
c = import "cffi"

main =
    p := (c.make-point 11 31)
    i := (c.make-inner -7 65000)
    o := (c.make-outer 123 i 3.5 1.25 true 200)
    d := (c.make-dbl 9 2.5)
    b := (c.copy-prefix "xyz" 2)
    z := (c.copy-prefix "xyz" 0)
    k := (c.copy-const)
    if (and
        (= (+ (c.sum-point p) p.x p.y) 84)
        (c.check-outer o)
        (= (c.sum-dbl d) 11.5)
        (c.not-bool false)
        (not (c.not-bool true))
        (= (c.sub-i8 -2 3) -5)
        (= (c.add-u16 65000 500) 65500)
        (= (c.sub-i64 -5000000000 7) -5000000007)
        (= (as f64 (c.mul-f32 1.5 2.5)) 3.75)
        (c.cstr-nonnull "x")
        (c.cstr-roundtrip "roundtrip")
        (= (len z) 0)
        (= (len b) 2)
        (= b[0] 120)
        (= b[1] 121)
        (= (len k) 3)
        (= k[0] 102)
        (= k[2] 105))
        (println "ffi ok")
    else
        (println "ffi bad")
    end
end
"#,
    );
    let exe = env!("CARGO_BIN_EXE_monk");
    run_checked(
        Command::new(exe)
            .current_dir(&dir)
            .args(["-L", ".", "-lfixture", "main.mk"]),
    );
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ffi ok\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn runs_slice_append_end_to_end() {
    let dir = temp_dir("append");
    write(
        &dir,
        "main.mk",
        r#"
type holder =
    items [..]i32
end

--@ i32 i32 []i32
build n step =
    mut out := (new [..]i32 0)
    mut i := 0
    while (< i n)
        (append out (* i step))
        i = (+ i 1)
    end
    out
end

main =
    xs := (build 7 10)
    mut rows := (new [..][..]u8 0)
    (append rows (new [..]u8 "abc"))
    (append rows (new [..]u8 "de"))
    (append rows[0] 'z')
    mut h := (new holder)
    h.items = (new [..]i32 0)
    (append h.items 4)
    (append h.items 5)
    ok := (and
        (= (len xs) 7)
        (= xs[0] 0)
        (= xs[3] 30)
        (= xs[6] 60)
        (= (len rows) 2)
        (= (len rows[0]) 4)
        (= rows[0][0] 97)
        (= rows[0][2] 99)
        (= rows[0][3] 122)
        (= (len rows[1]) 2)
        (= rows[1][1] 101)
        (= (len h.items) 2)
        (= h.items[0] 4)
        (= h.items[1] 5))
    if ok
        (println "append ok")
    else
        (println "append bad")
    end
end
"#,
    );
    let exe = env!("CARGO_BIN_EXE_monk");
    run_checked(Command::new(exe).current_dir(&dir).arg("main.mk"));
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "append ok\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn runs_slice_literals_end_to_end() {
    let dir = temp_dir("slice-literals");
    write(
        &dir,
        "main.mk",
        r#"
power = [100 10 1]
bytes = ['a' 'b' 'c']

main =
    --@ [..]i32
    mut xs := (new [..]i32 [1 2 3])
    xs[1] = 9
    (append xs 4)
    ok := (and
        (= power[0] 100)
        (= power[1] 10)
        (= power[2] 1)
        (= bytes[0] 'a')
        (= bytes[2] 'c')
        (= (len xs) 4)
        (= xs[1] 9)
        (= xs[3] 4))
    if ok
        (println "slice literals ok")
    else
        (println "slice literals bad")
    end
end
"#,
    );
    let exe = env!("CARGO_BIN_EXE_monk");
    run_checked(Command::new(exe).current_dir(&dir).arg("main.mk"));
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "slice literals ok\n"
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn runs_map_builtin_end_to_end() {
    let dir = temp_dir("map");
    write(
        &dir,
        "main.mk",
        r#"
--@ i32 i32
add-five x =
    (+ x 5)
end

main =
    xs := (new []i32 [1 2 3])
    factor := 3
    doubled := (map (fn x = (* x factor) end) xs)
    shifted := (map add-five xs)
    rows := (map (fn x = (new []u8 [(as u8 (+ 96 x))]) end) xs)
    none := (map (fn x = (* x 2) end) (new []i32 0))
    ok := (and
        (= (len doubled) 3)
        (= doubled[0] 3)
        (= doubled[1] 6)
        (= doubled[2] 9)
        (= (len shifted) 3)
        (= shifted[0] 6)
        (= shifted[2] 8)
        (= (len rows) 3)
        (= (len rows[0]) 1)
        (= rows[0][0] 97)
        (= rows[1][0] 98)
        (= rows[2][0] 99)
        (= (len none) 0))
    if ok
        (println "map ok")
    else
        (println "map bad")
    end
end
"#,
    );
    let exe = env!("CARGO_BIN_EXE_monk");
    run_checked(Command::new(exe).current_dir(&dir).arg("main.mk"));
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "map ok\n");
    fs::remove_dir_all(&dir).unwrap();
}


#[test]
fn runs_unboxed_option_handle_end_to_end() {
    let dir = temp_dir("option-handle");
    write(
        &dir,
        "main.mk",
        r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

link x y =
    x.next = (.some y)
    y.prev = (.some x)
end

main =
    mut a := (new node (.name "a"))
    mut b := (new node (.name "b"))
    region tmp
        (link a b)
    end
    match a.next
    .some n
        (println n.name)
    .none
        (println "none")
    end
    match b.prev
    .some p
        (println p.name)
    .none
        (println "none")
    end
end
"#,
    );
    let exe = env!("CARGO_BIN_EXE_monk");
    run_checked(Command::new(exe).current_dir(&dir).arg("main.mk"));
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "b\na\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn runs_clone_and_transmute_deep_cycles_end_to_end() {
    let dir = temp_dir("clone-cycles");
    write(
        &dir,
        "main.mk",
        r#"
type node =
    name []u8
    mark i32
    next (option node)
    prev (option node)
end

link x y =
    x.next = (.some y)
    y.prev = (.some x)
end

main =
    mut a := (new node (.name "a" .mark 0))
    mut b := (new node (.name "b" .mark 0))
    (link a b)
    c := (clone a main)
    match c.next
    .some d
        match d.prev
        .some e
            (println c.name)
            (println d.name)
            e.mark = 7
            if (= c.mark 7)
                (println "shared")
            else
                (println "unshared")
            end
            b.name = (new []u8 "old")
            (println d.name)
        .none
            (println "clone-missing-prev")
        end
    .none
        (println "clone-missing-next")
    end

    z := (transmute/deep c main)
    match z.next
    .some w
        match w.prev
        .some v
            (println z.name)
            (println w.name)
            v.mark = 9
            if (= z.mark 9)
                (println "deep-shared")
            else
                (println "deep-unshared")
            end
        .none
            (println "deep-missing-prev")
        end
    .none
        (println "deep-missing-next")
    end
end
"#,
    );
    let exe = env!("CARGO_BIN_EXE_monk");
    run_checked(Command::new(exe).current_dir(&dir).arg("main.mk"));
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "a\nb\nshared\nb\na\nb\ndeep-shared\n"
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn runs_tables_end_to_end() {
    let dir = temp_dir("table");
    write(
        &dir,
        "main.mk",
        r#"
get-num o fallback =
    match o
    .some v
        v
    .none
        fallback
    end
end

get-bytes o fallback =
    match o
    .some v
        v
    .none
        fallback
    end
end

type holder =
    entries (table i32 i32)
end

main =
    region r
        mut nums := (new (table i32 i32))
        nums[1] = 10
        nums[2] = 20
        nums[1] = 11
        mut flags := (new (table bool i32))
        flags[true] = 1
        flags[false] = 2
        mut weights := (new (table f64 i32))
        weights[1.5] = 7
        mut names := (new (table []u8 i32))
        names[(new []u8 0)] = 3
        names[(new []u8 "cat")] = 4
        names[(new []u8 "cat")] = 5
        mut h := (new holder)
        h.entries[9] = 90
        mut arr := (new [](table i32 i32) 1)
        arr[0][5] = 50

        mut base := (new (table i32 []u8))
        base[7] = (new []u8 "seven")
        mut copied := (clone base r)
        copied[8] = (new []u8 "eight")
        base[7] = (new []u8 "SEVEN")

        ok := (and
            (= (len nums) 2)
            (= (get-num nums[1] 0) 11)
            (= (get-num nums[2] 0) 20)
            (= (get-num nums[3] -1) -1)
            (= (len flags) 2)
            (= (get-num flags[true] 0) 1)
            (= (get-num flags[false] 0) 2)
            (= (get-num weights[1.5] 0) 7)
            (= (len names) 2)
            (= (get-num names[(new []u8 0)] -1) 3)
            (= (get-num names[(new []u8 "cat")] -1) 5)
            (= (get-num names[(new []u8 "dog")] -1) -1)
            (= (len h.entries) 1)
            (= (get-num h.entries[9] 0) 90)
            (= (len arr[0]) 1)
            (= (get-num arr[0][5] 0) 50)
            (= (len base) 1)
            (= (len copied) 2)
            (= (get-bytes base[7] (new []u8 ""))[0] 83)
            (= (get-bytes copied[7] (new []u8 ""))[0] 115)
            (= (get-bytes copied[8] (new []u8 ""))[0] 101))
        if ok
            (println "table ok")
        else
            (println "table bad")
        end
    end
end
"#,
    );
    let exe = env!("CARGO_BIN_EXE_monk");
    run_checked(Command::new(exe).current_dir(&dir).arg("main.mk"));
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "table ok\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn runs_table_entries_end_to_end() {
    let dir = temp_dir("table_entries");
    write(
        &dir,
        "main.mk",
        r#"

main =
    region r
        empty := (new (table i32 i32))
        mut nums := (new (table i32 i32))
        nums[2] = 20
        nums[1] = 10
        nums[3] = 30
        nums[2] = 21
        es := (table-entries nums)
        order-ok := (and
            (= (len es) 3)
            (= es[0].key 2)
            (= es[0].value 21)
            (= es[1].key 1)
            (= es[1].value 10)
            (= es[2].key 3)
            (= es[2].value 30))
        nums[2] = 99
        snapshot-ok := (= es[0].value 21)

        mut flags := (new (table bool i32))
        flags[false] = 1
        flags[true] = 2
        fs := (table-entries flags)
        bool-ok := (and
            (= fs[0].key false)
            (= fs[0].value 1)
            (= fs[1].key true)
            (= fs[1].value 2))

        mut weights := (new (table f64 i32))
        weights[1.5] = 7
        ws := (table-entries weights)
        float-ok := (and (= ws[0].key 1.5) (= ws[0].value 7))

        mut names := (new (table []u8 i32))
        names[(new []u8 "cat")] = 4
        names[(new []u8 "ant")] = 3
        ns := (table-entries names)
        key-ok := (and
            (= (len ns) 2)
            (= (len ns[0].key) 3)
            (= ns[0].key[0] 99)
            (= ns[0].value 4)
            (= (len ns[1].key) 3)
            (= ns[1].key[0] 97)
            (= ns[1].value 3))

        mut base := (new (table i32 []u8))
        base[7] = (new []u8 "seven")
        be := (table-entries base)
        base[7] = (new []u8 "SEVEN")
        handle-ok := (and
            (= (len be) 1)
            (= be[0].key 7)
            (= (len be[0].value) 5)
            (= be[0].value[0] 115))

        empty-ok := (= (len (table-entries empty)) 0)
        ok := (and
            order-ok
            snapshot-ok
            bool-ok
            float-ok
            key-ok
            handle-ok
            empty-ok)
        if ok
            (println "entries ok")
        else
            (println "entries bad")
        end
    end
end
"#,
    );
    let exe = env!("CARGO_BIN_EXE_monk");
    run_checked(Command::new(exe).current_dir(&dir).arg("main.mk"));
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "entries ok\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn runs_main_arena_lookup_after_branch_end_to_end() {
    let dir = temp_dir("main-arena");
    write(
        &dir,
        "main.mk",
        r#"
type node =
    name []u8
    next (option node)
    prev (option node)
end

main =
  mut v := (new node)
  match v.next
  .some x
    a := (clone v main)
  .none
    (println "-")
  end
  b := (clone v main)
end
"#,
    );
    let exe = env!("CARGO_BIN_EXE_monk");
    run_checked(Command::new(exe).current_dir(&dir).arg("main.mk"));
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "-\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn runs_fixed_arrays_end_to_end() {
    let dir = temp_dir("fixed-arrays");
    write(
        &dir,
        "main.mk",
        r#"

--@ [4]i32
nums = [10 20 30 40]

--@ [3]u8
letters = ['a' 'b' 'c']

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
    ok := (and
        (= (len nums) 4)
        (= nums[0] 10)
        (= nums[3] 40)
        (= (len nums[1:3]) 2)
        (= nums[1:3][1] 30)
        (= (count nums) 4)
        (= (count (copy nums main)) 4)
        (= (len letters) 3)
        (= letters[1] 98)
        (= (len words) 2)
        (= (len words[1]) 2)
        (= words[1][0] 121)
        (= (len blank) 4)
        (= blank[1] 0)
        (= (len fresh) 2)
        (= fresh[1] 8))
    (println letters)
    if ok
        (println "fixed arrays ok")
    else
        (println "fixed arrays bad")
    end
end
"#,
    );
    let exe = env!("CARGO_BIN_EXE_monk");
    run_checked(Command::new(exe).current_dir(&dir).arg("main.mk"));
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "abc\nfixed arrays ok\n"
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn runs_stack_constructors_slice_parameters_and_literal_copies() {
    let dir = temp_dir("stack-constructors");
    write(
        &dir,
        "main.mk",
        r#"
--@ []i32 i32
set-first xs =
    xs[0] = 99
    0
end

--@ []i32 u64
int-count xs =
    (len xs)
end

--@ []u8 u64
byte-count bytes =
    (len bytes)
end

main =
    explicit := ([2]i32 [2 7])
    inferred := ([]i32 [2 7])
    blank := ([2]i32)
    list := [2 7]
    flex := (new []i32 2)
    grow := (new [..]i32 2)
    (set-first explicit)
    (set-first flex)
    (set-first grow)
    mut a := "hi"
    mut b := "hi"
    a[0] = 'X'
    (println "{} {} {} {} {} {} {} {} {} {}" explicit[0] explicit[1] inferred[0] inferred[1] blank[0] list[1] flex[0] grow[0] (byte-count "abc") (int-count explicit))
    (println "{} {}" a b)
end
"#,
    );
    let exe = env!("CARGO_BIN_EXE_monk");
    run_checked(Command::new(exe).current_dir(&dir).arg("main.mk"));
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "99 7 2 7 0 7 99 99 3 2\nXi hi\n"
    );
    fs::remove_dir_all(&dir).unwrap();
}
