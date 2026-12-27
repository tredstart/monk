use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "monk-core-{}-{}-{}",
        std::process::id(),
        id,
        name
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn runs_core_library_program() {
    let dir = temp_dir("lib");
    let data = dir.join("data");
    let source = r#"
b = import "core/bytes"
parse = import "core/parse"
fmt = import "core/fmt"
path = import "core/path"
math = import "core/math"
env = import "core/env"
io = import "core/io"
fs = import "core/fs"

main =
  mut ok := true
  ok = (and ok (b.equal (b.copy-bytes "abc") "abc"))
  ok = (and ok (b.contains "abcabc" "cab"))
  fields := (b.split "a,,b," ',')
  ok = (and ok (= (len fields) 4))
  ok = (and ok (b.equal fields[1] ""))

  match (parse.parse-int "-9223372036854775808")
  .ok value
    ok = (and ok (b.equal (fmt.format-int value) "-9223372036854775808"))
  .err _
    ok = false
  end
  ok = (and ok (b.equal
    (fmt.format "{{x}} {}" (new []fmt.format-arg [.int 3]))
    "{x} 3"))
  match (parse.parse-uint "18446744073709551615")
  .ok value
    ok = (and ok (b.equal (fmt.format-uint value) "18446744073709551615"))
    ok = (and ok (b.equal
      (fmt.format "n={} ok={} name={} u={}"
        (new []fmt.format-arg [.int -7 .bool true .text "monk" .uint value]))
      "n=-7 ok=true name=monk u=18446744073709551615"))
  .err _
    ok = false
  end
  match (parse.parse-bool "false")
  .ok value
    ok = (and ok (not value))
  .err _
    ok = false
  end

  ok = (and ok (b.equal (path.join "a" "b") "a/b"))
  ok = (and ok (b.equal (path.dirname "/foo/bar") "/foo"))
  ok = (and ok (b.equal (path.basename "/foo/bar/") "bar"))
  ok = (and ok (b.equal (path.extension "a/b.txt") "txt"))
  ok = (and ok (= (math.clamp-i64 10 0 5) 5))
  ok = (and ok (= (math.abs-f64 -2.5) 2.5))

  match (env.get "MONK_CORE_TEST")
  .some value
    ok = (and ok (b.equal value "present"))
  .none
    ok = false
  end

  match (fs.write-file "__FILE__" "stored")
  .ok n
    ok = (and ok (= n 6))
  .err _
    ok = false
  end
  match (fs.read-file "__FILE__")
  .ok value
    ok = (and ok (b.equal value "stored"))
  .err _
    ok = false
  end
  match (fs.read-file "bad\0path")
  .ok _
    ok = false
  .err e
    ok = (and ok (b.equal (fs.error-message e) "invalid path"))
  end
  match (fs.remove-file "__FILE__")
  .ok _
    ok = true
  .err _
    ok = false
  end

  match (io.read-stdin)
  .ok input
    ok = (and ok (b.equal input "ping"))
  .err _
    ok = false
  end
  if ok
    match (fmt.print "core ")
    .ok _
      (fmt.println "ok")
    .err _
      (fmt.println "bad")
    end
  else
    (fmt.println "core bad")
  end
end
"#
    .replace("__FILE__", data.to_str().unwrap());
    let main = dir.join("main.mk");
    fs::write(&main, source).unwrap();

    let exe = env!("CARGO_BIN_EXE_monk");
    let status = Command::new(exe)
        .current_dir(&dir)
        .arg("main.mk")
        .status()
        .unwrap();
    assert!(status.success());

    let mut child = Command::new(dir.join("build/main"))
        .env("MONK_CORE_TEST", "present")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.as_mut().unwrap().write_all(b"ping").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "core ok\n");
    fs::remove_dir_all(&dir).unwrap();
}
