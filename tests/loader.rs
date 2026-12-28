use monk::{check, check_typed, load_file, lower};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "monk-modules-{}-{}-{}",
        std::process::id(),
        id,
        name
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(dir: &std::path::Path, name: &str, source: &str) {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, source).unwrap();
}

#[test]
fn loads_modules_with_qualified_exports() {
    let dir = temp_dir("exports");
    write(
        &dir,
        "lib/point.mk",
        r#"
type point =
    x i32
    y i32
end

--@ i32 i32 point
make-point x y =
    (new point (.x x .y y))
end

--@ point i32
point-sum p =
    (+ p.x p.y)
end

label = "point module"
"#,
    );
    write(
        &dir,
        "lib/extra.mk",
        r#"
point = import "lib/point"

--@ (point.point) (point.point) (point.point)
add-points a b =
    (point.make-point (+ a.x b.x) (+ a.y b.y))
end
"#,
    );
    write(
        &dir,
        "app/main.mk",
        r#"
point = import "lib/point"
extra = import "lib/extra"

--@ (point.point) i32
sum p =
    (+ p.x p.y)
end

main =
    a := (point.make-point 2 3)
    b := (extra.add-points a a)
    (println point.label)
    if (= (sum b) 10)
        (println "ok")
    else
        (println "bad")
    end
end
"#,
    );
    let entry = dir.join("app/main.mk");
    let program = load_file(&entry).unwrap();
    let errors = check(&program);
    assert!(errors.is_empty(), "expected no errors, got {errors:?}");
    let checked = check_typed(&program).unwrap();
    let qbe = lower(&program, &checked).unwrap();
    assert!(qbe.contains("$main"));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn aliases_imported_modules() {
    let dir = temp_dir("alias");
    write(
        &dir,
        "raylib.mk",
        r#"
type point =
    x i32
    y i32
end

--@ i32 i32 point
make-point x y =
    (new point (.x x .y y))
end

title = "raylib binding"
"#,
    );
    write(
        &dir,
        "extra.mk",
        r#"
raylib = import "raylib"

--@ (raylib.point) i32
point-x p =
    p.x
end
"#,
    );
    write(
        &dir,
        "main.mk",
        r#"
rl = import "raylib"
ex = import "extra"

--@ (rl.point) i32
sum p =
    (+ p.x p.y)
end

main =
    p := (rl.make-point 3 4)
    q := (new rl.point (.x 10 .y 20))
    (println rl.title)
    if (= (+ (sum p) (sum q) (ex.point-x p)) 40)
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
    let _ = check_typed(&program).unwrap();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn reports_missing_and_cyclic_modules() {
    let dir = temp_dir("errors");
    write(&dir, "main.mk", "missing = import \"missing\"\nmain = 0 end\n");
    let errors = load_file(&dir.join("main.mk")).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("not found")),
        "expected missing module error, got {errors:?}"
    );
    fs::remove_dir_all(&dir).unwrap();

    let dir = temp_dir("cycle");
    write(&dir, "a.mk", "b = import \"b\"\nmain = 0 end\n");
    write(&dir, "b.mk", "a = import \"a\"\n");
    let errors = load_file(&dir.join("a.mk")).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("cycle")),
        "expected cycle error, got {errors:?}"
    );
    fs::remove_dir_all(&dir).unwrap();
}


#[test]
fn rejects_extern_name_collisions() {
    let dir = temp_dir("extern-collision");
    write(
        &dir,
        "main.mk",
        r#"
f = 1

--@ i32
extern f = "f"
"#,
    );
    let errors = load_file(&dir.join("main.mk")).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("ordinary definition")),
        "expected extern/value collision, got {errors:?}"
    );
    fs::remove_dir_all(&dir).unwrap();

    let dir = temp_dir("extern-type-collision");
    write(
        &dir,
        "main.mk",
        r#"
type f =
    x i32
end

--@ i32
extern f = "f"
"#,
    );
    let errors = load_file(&dir.join("main.mk")).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("ordinary definition")),
        "expected extern/type collision, got {errors:?}"
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn qualifies_references_to_own_module_definitions() {
    let dir = temp_dir("own-refs");
    write(
        &dir,
        "lib/math.mk",
        r#"
base = 40

--@ i32 i32
plus-base x =
    (+ x base)
end

--@ i32
answer = (plus-base 2)
"#,
    );
    write(
        &dir,
        "main.mk",
        r#"
m = import "lib/math"

main =
    if (= m.answer 42)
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
    let checked = check_typed(&program).unwrap();
    lower(&program, &checked).unwrap();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn rejects_reserved_builtin_names_in_entry_and_modules() {
    let dir = temp_dir("reserved");
    write(&dir, "main.mk", "format = 1\n");
    let errors = load_file(&dir.join("main.mk")).unwrap_err();
    assert!(
        errors.iter().any(|error| {
            error
                .message
                .contains("`format` is reserved and cannot be defined or bound")
        }),
        "expected reserved name error, got {errors:?}"
    );
    fs::remove_dir_all(&dir).unwrap();

    let dir = temp_dir("reserved-module");
    write(&dir, "lib/bad.mk", "abs = 1\n");
    write(
        &dir,
        "main.mk",
        "m = import \"lib/bad\"\nmain = 0 end\n",
    );
    let errors = load_file(&dir.join("main.mk")).unwrap_err();
    assert!(
        errors.iter().any(|error| {
            error
                .message
                .contains("`abs` is reserved and cannot be defined or bound")
        }),
        "expected reserved module name error, got {errors:?}"
    );
    fs::remove_dir_all(&dir).unwrap();

    let dir = temp_dir("reserved-local");
    write(
        &dir,
        "main.mk",
        "--@ i32\nmain =\n    mut print := 1\n    print\nend\n",
    );
    let errors = load_file(&dir.join("main.mk")).unwrap_err();
    assert!(
        errors.iter().any(|error| {
            error
                .message
                .contains("`print` is reserved and cannot be defined or bound")
        }),
        "expected reserved local binding error, got {errors:?}"
    );
    fs::remove_dir_all(&dir).unwrap();
}
