use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "monk-test-{}-{}-{}",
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

fn monk(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_monk"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn runs_tests_and_excludes_them_from_normal_binary() {
    let dir = temp_dir("runs");
    write(
        &dir,
        "main.mk",
        r#"
main =
  (println "main ok")
end

test "math works" =
  (println "inside test")
  (assert (= (+ 1 2) 3) "1 + 2 = 3")
end
"#,
    );
    let output = monk(&dir, &["main.mk"]);
    assert!(
        output.status.success(),
        "compile failed: {}",
        text(&output.stderr)
    );
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(text(&output.stdout), "main ok\n");

    let output = monk(&dir, &["test", "main.mk"]);
    assert!(
        output.status.success(),
        "tests failed: {}",
        text(&output.stderr)
    );
    let stdout = text(&output.stdout);
    assert!(stdout.contains("inside test\n"), "{stdout}");
    assert!(stdout.contains("test \"math works\" ... ok\n"), "{stdout}");

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn failing_assert_reports_message() {
    let dir = temp_dir("fail");
    write(
        &dir,
        "main.mk",
        r#"
main =
  (println "normal program")
end

test "broken" =
  (assert (= 1 2) "one is not two")
end
"#,
    );
    let output = monk(&dir, &["test", "main.mk"]);
    assert!(!output.status.success());
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains("assertion failed: one is not two"),
        "{stderr}"
    );
    let output = monk(&dir, &["main.mk"]);
    assert!(
        output.status.success(),
        "normal compile failed: {}",
        text(&output.stderr)
    );
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(text(&output.stdout), "normal program\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn discovers_and_runs_every_test_file() {
    let dir = temp_dir("discover");
    write(
        &dir,
        "alpha.mk",
        r#"
test "alpha" =
  (assert true "alpha")
end
"#,
    );
    write(
        &dir,
        "nested/beta.mk",
        r#"
test "beta" =
  (assert true "beta")
end
"#,
    );
    write(
        &dir,
        "nested/helper.mk",
        "helper = 1\n",
    );
    let output = monk(&dir, &["test"]);
    assert!(
        output.status.success(),
        "tests failed: {}",
        text(&output.stderr)
    );
    let stdout = text(&output.stdout);
    assert!(stdout.contains("test \"alpha\" ... ok\n"), "{stdout}");
    assert!(stdout.contains("test \"beta\" ... ok\n"), "{stdout}");
    assert!(!stdout.contains("helper"), "{stdout}");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn assert_works_in_normal_programs() {
    let dir = temp_dir("assert-main");
    write(
        &dir,
        "main.mk",
        r#"
main =
  (assert (= 1 1) "fine")
  (println "done")
end
"#,
    );
    let output = monk(&dir, &["main.mk"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(text(&output.stdout), "done\n");
    fs::remove_dir_all(&dir).unwrap();
}
