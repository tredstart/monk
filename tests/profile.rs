use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "monk-profile-test-{}-{}-{}",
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
        .env("MONK_HOME", env!("CARGO_MANIFEST_DIR"))
        .args(args)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

const PROFILED_PROGRAM: &str = r#"
type (owning box) =
  data []u8
end

main =
  mut b := (new box)
  using b
    mut i := 0
    while (< i 5)
      b.data = (format "item={}" i)
      i = (+ i 1)
    end
  end
  (println "ok")
end
"#;

fn compile(dir: &Path, profile: bool) {
    let args: &[&str] = if profile {
        &["--profile", "main.mk"]
    } else {
        &["main.mk"]
    };
    let output = monk(dir, args);
    assert!(
        output.status.success(),
        "compile failed: {}",
        text(&output.stderr)
    );
}

#[test]
fn profile_flag_records_sites_only_in_profile_build() {
    let dir = temp_dir("flag");
    write(&dir, "main.mk", PROFILED_PROGRAM);

    compile(&dir, false);
    let normal_tsv = dir.join("normal.tsv");
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .env_remove("BAMM_PROFILE_OUT")
        .env("BAMM_PROFILE_OUT", &normal_tsv)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(text(&output.stdout), "ok\n");
    assert!(!normal_tsv.exists(), "normal runtime wrote a profile TSV");

    compile(&dir, true);
    let profile_tsv = dir.join("profile.tsv");
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .env("BAMM_PROFILE_OUT", &profile_tsv)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(text(&output.stdout), "ok\n");
    let tsv = fs::read_to_string(&profile_tsv).unwrap();
    assert!(tsv.contains("version\t1\n"), "{tsv}");
    assert!(tsv.contains("totals\t"), "{tsv}");
    assert!(tsv.contains("site\t"), "{tsv}");
    assert!(tsv.contains("monk_fn_main_"), "{tsv}");
    assert!(
        !text(&output.stderr).contains("bamm memory profile"),
        "TSV mode should not print the human table: {}",
        text(&output.stderr)
    );

    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .env_remove("BAMM_PROFILE_OUT")
        .output()
        .unwrap();
    assert!(output.status.success());
    let stderr = text(&output.stderr);
    assert!(stderr.contains("bamm memory profile"), "{stderr}");
    assert!(stderr.contains("monk_fn_main_"), "{stderr}");

    fs::remove_dir_all(&dir).unwrap();
}

fn compile_profiler(dir: &Path) -> PathBuf {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/monk-profile.mk");
    let output = monk(dir, &[script.to_str().unwrap()]);
    assert!(
        output.status.success(),
        "profiler compile failed: {}",
        text(&output.stderr)
    );
    dir.join("build/monk-profile")
}

#[test]
fn profile_script_renders_memory_report() {
    let dir = temp_dir("script");
    write(&dir, "main.mk", PROFILED_PROGRAM);
    compile(&dir, true);
    let profiler = compile_profiler(&dir);
    let report = dir.join("report.html");
    let output = Command::new(&profiler)
        .args(["mem", "-o"])
        .arg(&report)
        .arg("--")
        .arg(dir.join("build/main"))
        .current_dir(&dir)
        .env_remove("BAMM_PROFILE_OUT")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "monk-profile failed: {}",
        text(&output.stderr)
    );
    let html = fs::read_to_string(&report).unwrap();
    assert!(html.contains("Monk profile report"), "{html}");
    assert!(html.contains("Allocation sites"), "{html}");
    assert!(html.contains("monk_fn_main_"), "{html}");
    assert!(html.contains("Live bytes"), "{html}");
    assert!(html.contains("Churn"), "{html}");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn checkpoint_profiles_count_promotions_and_reused_slots_once() {
    let dir = temp_dir("checkpoint");
    write(
        &dir,
        "main.mk",
        r#"
main =
  subregion scratch
    garbage := (new []u8 31)
    kept := (new []u8 17)
    promoted := (escape kept)
  end
  mut i := 0
  while (< i 100)
    subregion scratch
      temp := (new []u8 64)
    end
    i = (+ i 1)
  end
end
"#,
    );
    compile(&dir, true);
    let path = dir.join("profile.tsv");
    let output = Command::new(dir.join("build/main"))
        .current_dir(&dir)
        .env("BAMM_PROFILE_OUT", &path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
    let report = fs::read_to_string(path).unwrap();
    let totals = report
        .lines()
        .find(|line| line.starts_with("totals\t"))
        .unwrap();
    let fields = totals.split('\t').collect::<Vec<_>>();
    assert_eq!(
        &fields[1..7],
        &["1", "17", "2", "81", "102", "6448"],
        "{report}"
    );
    let sites: Vec<_> = report
        .lines()
        .filter(|line| line.starts_with("site\t"))
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .collect();
    assert!(
        sites.iter().any(|s| s[2] == "1" && s[3] == "17"),
        "{report}"
    );
    assert!(
        sites
            .iter()
            .any(|s| s[3] == "0" && s[5] == "64" && s[6] == "100"),
        "{report}"
    );
    fs::remove_dir_all(dir).unwrap();
}
