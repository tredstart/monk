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
        qbe.contains("$monk_stack_alloc"),
        "expected stack storage allocation in stack-only QBE:\n{qbe}"
    );
}

#[test]
fn new_expressions_call_region_allocation() {
    for src in [
        r#"
main =
  x := (new i32 7)
  (println "{}" x)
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
            qbe.contains("call $bamm_alloc_in"),
            "expected region allocation in QBE:\n{qbe}"
        );
    }
}
