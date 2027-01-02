use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn qbe(src: &str) -> String {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "monk-qbe-stack-{}-{id}.mk",
        std::process::id()
    ));
    fs::write(&path, src).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_monk"))
        .arg("--emit-qbe")
        .arg(&path)
        .output()
        .unwrap();
    let _ = fs::remove_file(&path);
    assert!(
        output.status.success(),
        "monk --emit-qbe failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn run_poisoned(src: &str) -> std::process::Output {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("monk-poison-{}-{id}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("poison.mk"), src).unwrap();
    let compile = Command::new(env!("CARGO_BIN_EXE_monk"))
        .arg("poison.mk")
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new(dir.join("build/poison"))
        .current_dir(&dir)
        .env("MONK_POISON", "1")
        .output()
        .unwrap();
    fs::remove_dir_all(&dir).unwrap();
    run
}

#[test]
fn stack_only_programs_do_not_call_bamm_alloc() {
    let qbe = qbe(
        r#"
type point =
  x i32
  y i32
end

type (pair a b) =
  first a
  second b
end

union shape =
  dot
  line (pair i32 i32)
end

type card =
  name []u8
  age i32
end

--@ [4]i32
static-nums = [1 2 3 4]

--@ [2][]u8
static-words = ["hi" "yo"]

--@ []u8
static-word = "static"

--@ [3]i32
static-blank = ([3]i32)

--@ i32 i32 point
make-point x y =
  (point x y)
end

--@ i32 []u8
sign-name n =
  if (= n 0)
    "zero"
  else
    "nonzero"
  end
end

--@ i32 (option point)
maybe-point n =
  if (> n 0)
    (.some (point n (+ n 1)))
  else
    .none
  end
end

--@ i32 (result i32 []u8)
checked n =
  if (> n 0)
    .ok n
  else
    .err "neg"
  end
end

--@ i32 shape
make-shape n =
  if (= n 0)
    .dot
  else
    (.line (pair n (+ n 1)))
  end
end

--@ i32 card
make-card age =
  (card (sign-name age) age)
end

--@ [4]i32 [4]i32
copy-fixed xs =
  ys := ([4]i32 [xs[0] xs[1] xs[2] xs[3]])
  ys
end

--@ []u8 []u8
forward-literal s =
  s
end

main =
  p := (make-point 1 2)
  q := (copy-fixed (copy-fixed static-nums))
  s := (sign-name 0)
  words := ["a" "b"]
  blank := ([2]i32 [7 8])
  local-blank := ([2]i32)
  inferred := ([]i32 [3 4])
  greeting := "hello"
  matched := match (maybe-point 5)
  .some pt
    (+ pt.x pt.y)
  .none
    0
  end
  choice := match (make-shape 1)
  .dot
    0
  .line pair
    (+ pair.first pair.second)
  end
  card := (make-card 9)
  result := (checked 3)
  maybe := match result
  .ok value
    value
  .err message
    (as i32 (len message))
  end
  forwarded := (forward-literal "abc")
  t1 := (+ p.x q[0])
  t2 := (+ (as i32 (len s)) (as i32 (len words[0])))
  t3 := (+ (+ blank[0] local-blank[1]) (+ inferred[1] (as i32 (len greeting))))
  t4 := (+ matched choice)
  t5 := (+ card.age maybe)
  total := (+ (+ t1 t2) (+ (+ t3 t4) (+ t5 (as i32 (len forwarded)))))
  last := static-nums[3]
  (println "{} {} {}" total last (len static-word))
  0
end
"#,
    );
    assert!(
        !qbe.contains("$bamm_alloc"),
        "unexpected region allocation in stack-only QBE:\n{qbe}"
    );
    assert!(
        qbe.contains("=l alloc8 ") && qbe.contains("call $bamm_local_init("),
        "expected native stack storage and checked entries"
    );
    assert!(
        !qbe.contains("$monk_stack_") && !qbe.contains("$bamm_handle_bind"),
        "stack values must not use a global buffer or runtime entry pool"
    );
}

#[test]
fn new_expressions_call_region_allocation() {
    for src in [
        r#"
type cell =
  value i32
end
main =
  x := (new cell 7)
  (println "{}" x.value)
  0
end
"#,
        r#"
main =
  xs := (new []i32 2)
  (println "{}" (len xs))
  0
end
"#,
        r#"
main =
  xs := (new [..]i32 2)
  (println "{}" (len xs))
  0
end
"#,
    ] {
        let qbe = qbe(src);
        assert!(
            qbe.contains("call $bamm_alloc_in(") || qbe.contains("call $bamm_alloc_array_in("),
            "expected region allocation in QBE:\n{qbe}"
        );
    }
}


#[test]
fn constructor_writes_to_caller_backing() {
    let text = qbe(r#"
type point =
  x i32
  y i32
end
--@ i32 i32 point
new-point x y =
  (point x y)
end
main =
  p := (new-point 2 3)
  (println p.x)
end
"#);
    assert!(text.contains("call $bamm_local_init(l %backing, l 8, l 4,"));
    assert!(text.contains("=l alloc8 96"));
    assert!(!text.contains("call $bamm_alloc"));
    let point = text
        .split_once("function :bamm_handle $monk_fn_new_2Dpoint_")
        .unwrap()
        .1;
    let point = point.split_once("\n}").unwrap().0;
    assert_eq!(point.matches("call $bamm_handle_at(").count(), 1);
    assert!(point.contains(", l 0, l 8)"));
    assert_eq!(point.matches("storew ").count(), 2);
    assert!(!point.contains("bamm_handle_write"));
}

#[test]
fn tour_skips_unreachable_functions_and_overwritten_defaults() {
    let text = qbe(include_str!("../examples/tour.mk"));
    assert!(!text.contains("$monk_init_globals"));
    assert!(!text.contains("$monk_g_"));
    assert!(!text.contains("$monk_fn_new_2Dpoint_"));
    let add = text
        .split_once("function $monk_fn_add_2Dstudent_")
        .unwrap()
        .1;
    let add = add.split_once("\n}").unwrap().0;
    assert_eq!(add.matches("call $bamm_alloc_in(").count(), 2);
    assert!(!add.contains("call $bamm_handle_region("));
}

#[test]
fn dead_stack_slots_are_poisoned_and_live_results_survive() {
    let src = r#"
type point =
  x i32
  y i32
end

--@ i32 point
mk i =
  p := (point i (+ i 1))
  p
end

--@ i32 i32
add-one x =
  y := (+ x 1)
  y
end

main =
  q := (mk 2)
  (println "{} {}" (add-one 3) q.y)
  0
end
"#;
    let text = qbe(src);
    assert!(text.contains("call $bamm_poison("), "expected stack poisoning in QBE:\n{text}");
    let add = text
        .split_once("$monk_fn_add_2Done_")
        .expect("add-one function")
        .1;
    let add = add.split_once("\n}").unwrap().0;
    assert!(add.contains("call $bamm_poison("), "dead local not poisoned:\n{add}");

    let run = run_poisoned(src);
    assert!(
        run.status.success(),
        "poisoned run failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "4 3\n");
}

#[test]
fn call_result_backing_survives_branch_scope_poison() {
    let src = r#"
type (cell t) =
  value t
end

--@ i32 []u8
mk-str i = "abc" end

main =
  mut holder := (new (cell (option []u8)) .none)
  src := if true
    (mk-str 2)
  else
    ""
  end
  holder.value = (.some (transmute src main))
  out := match holder.value
    .some s
      s
    .none
      ""
  end
  (println "{}" (as i32 out[1]))
end
"#;
    let run = run_poisoned(src);
    assert!(
        run.status.success(),
        "poisoned run failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "98\n");
}

#[test]
fn stack_views_keep_runtime_bounds_checks() {
    for value in ["\"ab\"", "[1 2]"] {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("monk-bounds-{}-{id}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let source = format!("main =\n  x := {value}\n  (println x[(len x)])\nend\n");
        fs::write(dir.join("bounds.mk"), source).unwrap();
        let compile = Command::new(env!("CARGO_BIN_EXE_monk"))
            .current_dir(&dir).arg("bounds.mk").output().unwrap();
        assert!(compile.status.success(), "{}", String::from_utf8_lossy(&compile.stderr));
        let run = Command::new(dir.join("build/bounds")).current_dir(&dir).output().unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(!run.status.success());
        assert!(String::from_utf8_lossy(&run.stderr).contains("index out of bounds"));
    }
}
