use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "monk-builtins-{}-{}-{}",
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

fn run_checked(command: &mut Command) {
    let status = command.status().unwrap();
    assert!(status.success(), "{command:?} failed with {status}");
}

fn build_and_run(dir: &Path, extra_args: &[&str]) -> Output {
    let exe = env!("CARGO_BIN_EXE_monk");
    let mut command = Command::new(exe);
    command.current_dir(dir);
    for arg in extra_args {
        command.arg(arg);
    }
    command.arg("main.mk");
    run_checked(&mut command);
    let output = Command::new(dir.join("build/main"))
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "program failed: status={} stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn infers_literal_bindings_from_return_context() {
    let dir = temp_dir("literal-context");
    write(
        &dir,
        "main.mk",
        r#"
--@ u64 u64
pow2 n =
    mut res := 1
    mut i := 0
    while (< i n)
        res = (* res 2)
        i = (+ i 1)
    end
    res
end

--@ u64
arith-return =
    mut x := 1
    x = (* x 3)
    (+ x 2)
end

main =
    (println "{} {}" (pow2 40) (arith-return))
end
"#,
    );
    let output = build_and_run(&dir, &[]);
    assert_eq!(stdout_text(&output), "1099511627776 5\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn runs_format_arguments_in_order_and_once() {
    let dir = temp_dir("arg-order");
    write(
        &dir,
        "main.mk",
        r#"
--@ i32 i32
noisy x =
  (print x)
  7
end

--@ i32 i32
left x =
  (print "L")
  x
end

--@ i32 i32
right x =
  (print "R")
  x
end

main =
  (println "id={}" (noisy 1))
  (println "{}:{}" (left 1) (right 2))
end
"#,
    );
    let output = build_and_run(&dir, &[]);
    assert_eq!(stdout_text(&output), "1id=7\nLR1:2\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn runs_format_and_numeric_builtins_end_to_end() {
    let dir = temp_dir("builtins");
    write(
        &dir,
        "main.mk",
        r#"
type (owning box) =
  data []u8
end

--@ [3]u8
fixed = ['a' 'b' 'c']

--@ i64
imin = -9223372036854775808

--@ i32 i32
wrap x =
  (+ (mod (- x 1) 6) 1)
end

main =
  s := (new []u8 "hi")
  mut g := (new [..]u8 0)
  (append g 'x')
  (append g 'y')
  raw := "abc"

  (println "{} {} {} {} {}" s g fixed raw (new []u8 "!"))
  (println raw)

  (println "{} {} {} {}"
    (as i8 -5) (as i16 -300) (as i32 -70000) (as i64 -5000000000))
  (println "{} {} {} {}"
    (as u8 200) (as u16 60000) (as u32 3000000000) (as u64 -1))
  (println "{} {}"
    (as f32 1.5) (as f64 2.25))
  (println "{} {} {} {}" true false 'A' (as u8 7))

  (println "{{x}} {} }}" 3)
  (println "no args {{ok}}")
  (println "{}" (format "raw={}" 9))
  (println "{}" "")
  (println "")
  if (and (= (len (format "{}" "")) 0) (= (len (format "")) 0))
    (println "empty ok")
  else
    (println "empty bad")
  end

  (println "{} {} {}" (mod -1 6) (mod 7 -6) (mod -12 6))
  (println "{} {}" (% -1 6) (% 7 -6))
  (println "{} {}" (wrap 0) (wrap 7))

  (println "{} {} {} {} {}"
    (abs -3) (abs -2.5) (min 4 2) (max 1 5) (clamp 9 1 4))
  (println "{} {}"
    (abs imin) (abs (as i32 -2147483648)))
  (println "{} {} {}"
    (clamp 3 5 1) (min 2 2) (max 2 2))
  (println "{} {} {}"
    (min 3 (as i64 5)) (max 1.5 (as f32 2.5)) (min 2.5 1.5))

  mut b := (new box)
  using b
    b.data = (format "in-using={}" 42)
  end
  (println b.data)
  region local
    text := (format "{}" "in-region")
    (println text)
  end
end
"#,
    );
    let output = build_and_run(&dir, &[]);
    assert_eq!(
        stdout_text(&output),
        concat!(
            "hi xy abc abc !\n",
            "abc\n",
            "-5 -300 -70000 -5000000000\n",
            "200 60000 3000000000 18446744073709551615\n",
            "1.5 2.25\n",
            "true false 65 7\n",
            "{x} 3 }\n",
            "no args {ok}\n",
            "raw=9\n",
            "\n",
            "\n",
            "empty ok\n",
            "5 -5 0\n",
            "-1 1\n",
            "6 1\n",
            "3 2.5 2 5 4\n",
            "-9223372036854775808 -2147483648\n",
            "5 2 2\n",
            "3 2.5 1.5\n",
            "in-using=42\n",
            "in-region\n",
        )
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn println_in_using_and_loop_does_not_grow_memory() {
    let dir = temp_dir("memory");
    let root = env!("CARGO_MANIFEST_DIR");
    write(
        &dir,
        "fixture.c",
        r#"
#include "bamm.h"
#include <stdint.h>

int64_t test_live_handles(void) {
    bamm_stats s;
    bamm_stats_get(&s);
    return (int64_t)s.live_handles;
}
int64_t test_live_bytes(void) {
    bamm_stats s;
    bamm_stats_get(&s);
    return (int64_t)s.live_bytes;
}
int64_t test_committed_bytes(void) {
    bamm_stats s;
    bamm_stats_get(&s);
    return (int64_t)s.committed_bytes;
}
int64_t test_open_contexts(void) {
    bamm_stats s;
    bamm_stats_get(&s);
    return (int64_t)s.open_contexts;
}
"#,
    );
    run_checked(
        Command::new("cc")
            .current_dir(&dir)
            .args([
                "-std=c11",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-c",
                "fixture.c",
                "-o",
                "fixture.o",
                "-I",
                root,
            ]),
    );
    run_checked(
        Command::new("ar")
            .current_dir(&dir)
            .args(["rcs", "libfixture.a", "fixture.o"]),
    );
    write(
        &dir,
        "main.mk",
        r#"
type (owning box) =
  items []i32
end

--@ i64
extern c-live-handles = "test_live_handles"
--@ i64
extern c-live-bytes = "test_live_bytes"
--@ i64
extern c-committed-bytes = "test_committed_bytes"
--@ i64
extern c-open-contexts = "test_open_contexts"

main =
  mut b := (new box)
  using b
    (println "warm")
    h0 := (c-live-handles)
    b0 := (c-live-bytes)
    c0 := (c-committed-bytes)
    o0 := (c-open-contexts)
    mut i := 0
    while (< i 1000)
      (println "{}:payload" i)
      i = (+ i 1)
    end
    h1 := (c-live-handles)
    b1 := (c-live-bytes)
    c1 := (c-committed-bytes)
    o1 := (c-open-contexts)
    if (and (= h1 h0) (= b1 b0) (= c1 c0) (= o1 o0))
      (println "memory ok")
    else
      (println "memory bad {} {} {} {} {} {} {} {}"
        h0 b0 c0 o0 h1 b1 c1 o1)
    end
  end
end
"#,
    );
    let output = build_and_run(&dir, &["-L", ".", "-lfixture"]);
    let text = stdout_text(&output);
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("warm"));
    assert_eq!(lines.next(), Some("0:payload"));
    assert_eq!(lines.nth(998), Some("999:payload"));
    assert_eq!(lines.next(), Some("memory ok"));
    assert_eq!(lines.next(), None);
    fs::remove_dir_all(&dir).unwrap();
}
