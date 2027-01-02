//! Whole-language runtime fuzzer for Monk.
//!
//! Each case is generated as a small well-typed program, parsed and checked,
//! interpreted without freeing anything, then lowered, compiled and run with
//! `MONK_POISON=1`. An accepted program that fails to lower, crashes, or
//! prints anything other than the interpreter's prediction is a bug.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use monk::{check_typed, lower, parse};

#[path = "fuzz_run/value.rs"]
mod value;
#[path = "fuzz_run/interp.rs"]
mod interp;
#[path = "fuzz_run/gen.rs"]
mod generator;

use generator::{CalleeArg, Case, Plan};

fn env_number(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

struct Runner {
    dir: PathBuf,
    runtime: PathBuf,
}

impl Runner {
    fn new() -> Result<Self, String> {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("fuzz-run-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let runtime = dir.join("bamm.o");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("bamm.c");
        let status = Command::new("cc")
            .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-O2", "-fPIC", "-c"])
            .arg(&source)
            .arg("-o")
            .arg(&runtime)
            .status()
            .map_err(|e| format!("failed to run cc for runtime: {e}"))?;
        if !status.success() {
            return Err("failed to compile bamm.c".into());
        }
        Ok(Self { dir, runtime })
    }

    fn build_and_run(&self, qbe: &str) -> Result<Vec<u8>, String> {
        let qbe_path = self.dir.join("case.qbe");
        let asm_path = self.dir.join("case.s");
        let exe_path = self.dir.join("case");
        std::fs::write(&qbe_path, qbe).map_err(|e| e.to_string())?;
        let qbe_out = Command::new("qbe")
            .arg("-o")
            .arg(&asm_path)
            .arg(&qbe_path)
            .output()
            .map_err(|e| format!("failed to run qbe: {e}"))?;
        if !qbe_out.status.success() {
            return Err(format!(
                "qbe failed: {}",
                String::from_utf8_lossy(&qbe_out.stderr)
            ));
        }
        let cc_out = Command::new("cc")
            .arg(&self.runtime)
            .arg(&asm_path)
            .arg("-o")
            .arg(&exe_path)
            .output()
            .map_err(|e| format!("failed to run cc: {e}"))?;
        if !cc_out.status.success() {
            return Err(format!(
                "cc failed: {}",
                String::from_utf8_lossy(&cc_out.stderr)
            ));
        }
        let run = Command::new("timeout")
            .arg("5")
            .arg(&exe_path)
            .env("MONK_POISON", "1")
            .output()
            .map_err(|e| format!("failed to run case: {e}"))?;
        if !run.status.success() {
            let code = run
                .status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "signal".into());
            return Err(format!(
                "program failed (status {code}): {}",
                String::from_utf8_lossy(&run.stderr)
            ));
        }
        Ok(run.stdout)
    }
}

struct Report {
    accepted: BTreeMap<String, u64>,
    failures: Vec<String>,
    checked: u64,
    rejected: u64,
}

impl Report {
    fn new() -> Self {
        let mut accepted = BTreeMap::new();
        for name in generator::SOURCES
            .iter()
            .chain(generator::DESTS.iter())
            .chain(generator::CONTEXTS.iter())
            .chain(generator::MOVES.iter())
        {
            accepted.insert((*name).to_string(), 0);
        }
        for ty in generator::TYPES {
            accepted.insert(ty.label().to_string(), 0);
        }
        accepted.insert("callee-stack".into(), 0);
        accepted.insert("callee-dynamic".into(), 0);
        Self {
            accepted,
            failures: Vec::new(),
            checked: 0,
            rejected: 0,
        }
    }

    fn bump(&mut self, key: &str) {
        *self.accepted.entry(key.to_string()).or_insert(0) += 1;
    }

    fn check_one(&mut self, runner: &Runner, src: &str, tag: &str, plan: Option<&Plan>) {
        let program = match parse(src) {
            Ok(program) => program,
            Err(error) => {
                self.failures
                    .push(format!("{tag}: parse error {error}\n{src}"));
                return;
            }
        };
        let checked = match check_typed(&program) {
            Ok(checked) => checked,
            Err(errors) => {
                self.rejected += 1;
                if std::env::var_os("FUZZ_DEBUG").is_some() {
                    let msg = errors
                        .iter()
                        .map(|e| e.to_string())
                        .collect::<Vec<_>>()
                        .join("; ");
                    eprintln!("REJECT {tag}: {msg}");
                }
                return;
            }
        };
        self.checked += 1;
        if let Some(plan) = plan {
            self.bump(plan.source.label());
            self.bump(plan.dest.label());
            self.bump(plan.context.label());
            self.bump(plan.ty.label());
            self.bump(plan.mov.label());
            self.bump(match plan.callee_arg {
                CalleeArg::Stack => "callee-stack",
                CalleeArg::Dynamic => "callee-dynamic",
            });
        }
        let mut interp = match interp::Interpreter::new(&program, &checked) {
            Ok(interp) => interp,
            Err(error) => {
                self.failures
                    .push(format!("{tag}: interpreter setup error {error}\n{src}"));
                return;
            }
        };
        if let Err(error) = interp.run() {
            self.failures
                .push(format!("{tag}: interpreter error {error}\n{src}"));
            return;
        }
        let expected = interp.out.clone();
        let qbe = match lower(&program, &checked) {
            Ok(qbe) => qbe,
            Err(error) => {
                self.failures
                    .push(format!("{tag}: lowering failed: {error}\n{src}"));
                return;
            }
        };
        match runner.build_and_run(&qbe) {
            Err(error) => {
                self.failures
                    .push(format!("{tag}: runtime failed: {error}\n{src}"));
            }
            Ok(stdout) => {
                if stdout != expected {
                    self.failures.push(format!(
                        "{tag}: stdout mismatch\n  expected {:?}\n  actual   {:?}\n{src}",
                        String::from_utf8_lossy(&expected),
                        String::from_utf8_lossy(&stdout)
                    ));
                }
            }
        }
    }
}

fn run_case(plan: &Plan) -> (String, String) {
    let src = generator::generate(plan);
    (generator::plan_label(plan), src)
}

#[test]
fn whole_language_fuzzer() {
    let iters = env_number("FUZZ_ITERS", 120);
    let seed = env_number("FUZZ_SEED", 1);
    let runner = Runner::new().expect("runtime build");
    let mut report = Report::new();

    for plan in generator::curated_cases() {
        let (tag, src) = run_case(&plan);
        report.check_one(&runner, &src, &tag, Some(&plan));
    }
    for (tag, src) in generator::special_cases() {
        report.check_one(&runner, &src, tag, None);
    }
    // Every shard runs the curated cases; the random ones are split between shards.
    let shard = env_number("FUZZ_SHARD", 0) as usize;
    let shards = env_number("FUZZ_SHARDS", 1).max(1) as usize;
    for plan in generator::random_plans(seed, iters)
        .into_iter()
        .skip(shard)
        .step_by(shards)
    {
        let (tag, src) = run_case(&plan);
        report.check_one(&runner, &src, &tag, Some(&plan));
    }

    println!(
        "seed {seed}: {} checked, {} rejected, {} failures",
        report.checked,
        report.rejected,
        report.failures.len()
    );
    for (name, count) in &report.accepted {
        println!("  accepted {name}: {count}");
    }
    let mut zero: Vec<&str> = report
        .accepted
        .iter()
        .filter(|(_, count)| **count == 0)
        .map(|(name, _)| name.as_str())
        .collect();
    zero.sort();

    if !report.failures.is_empty() {
        for failure in report.failures.iter().take(12) {
            eprintln!("\n=== FAILURE ===\n{failure}");
        }
        panic!(
            "{} counterexample(s) found; {} choice(s) had zero accepted cases: {:?}",
            report.failures.len(),
            zero.len(),
            zero
        );
    }
    assert!(
        zero.is_empty(),
        "choices with zero accepted cases: {zero:?}"
    );
}

#[allow(dead_code)]
fn _keep_case(_: Case) {}
