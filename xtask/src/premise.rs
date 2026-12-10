//! `cargo xtask premise`: run `premises/*.sh` (does the 3.0 behaviour a rule
//! relies on really happen?) and `premises/fixes/*.sh` (does each suggested
//! fix really work?) against a real Git binary.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(120);
const SKIP_EXIT: i32 = 77;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    /// A real `WITH_BREAKING_CHANGES` build.
    Next,
    /// Current Git with the 3.0 defaults injected at system scope.
    Sim,
    /// The oldest supported Git: fix scripts only.
    Min,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Next => "next",
            Mode::Sim => "sim",
            Mode::Min => "min",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Premise,
    Fix,
}

struct Opts {
    git: Option<PathBuf>,
    bash: Option<PathBuf>,
    mode: Mode,
    premises: bool,
    fixes: bool,
    strict: bool,
    filters: Vec<String>,
}

const HELP: &str = "\
usage: cargo xtask premise [OPTIONS] [RULE...]

Run premise scripts (premises/G*.sh) and fix scripts (premises/fixes/G*.sh)
against a real Git. RULE filters by prefix (G31, G3701).

options:
  --git PATH     git binary under test (default: git on PATH)
  --mode MODE    next | sim | min (default: sim)
                   next  real WITH_BREAKING_CHANGES build, nothing injected
                   sim   current Git + 3.0 defaults at system scope (Git >= 2.47);
                         code-gated premises are skipped
                   min   oldest supported Git (2.25): fix scripts only
  --fixes        run fix scripts only
  --all          run premises and fix scripts
  --strict       a skipped script fails the run (use on git-next in CI)
  --bash PATH    bash to run the scripts (default: from Git for Windows, else PATH)

exit: 0 all held, 1 a script failed (or skipped under --strict), 2 setup error";

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        git: None,
        bash: None,
        mode: Mode::Sim,
        premises: true,
        fixes: false,
        strict: false,
        filters: Vec::new(),
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match a.as_str() {
            "--git" => o.git = Some(value("--git")?.into()),
            "--bash" => o.bash = Some(value("--bash")?.into()),
            "--mode" => {
                o.mode = match value("--mode")?.as_str() {
                    "next" => Mode::Next,
                    "sim" => Mode::Sim,
                    "min" => Mode::Min,
                    m => return Err(format!("unknown mode `{m}`")),
                }
            }
            "--fixes" => (o.premises, o.fixes) = (false, true),
            "--all" => (o.premises, o.fixes) = (true, true),
            "--strict" => o.strict = true,
            "-h" | "--help" => return Err(String::new()),
            f if f.starts_with('-') => return Err(format!("unknown option `{f}`")),
            f => o.filters.push(f.to_ascii_uppercase()),
        }
    }
    if o.mode == Mode::Min {
        // Premises assert 3.0 behaviour, which old Git does not have by design.
        (o.premises, o.fixes) = (false, true);
    }
    Ok(o)
}

pub fn run(args: &[String]) -> ExitCode {
    let o = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("xtask premise: {e}\n");
            }
            eprintln!("{HELP}");
            return ExitCode::from(2);
        }
    };
    match run_opts(&o) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("xtask premise: {e}");
            ExitCode::from(2)
        }
    }
}

struct Job {
    kind: Kind,
    rule: String,
    path: PathBuf,
}

enum Outcome {
    Pass,
    Skip(String),
    Fail(String),
    NotApplicable(String),
}

fn run_opts(o: &Opts) -> Result<bool, String> {
    let root = repo_root();
    let git = match &o.git {
        Some(g) => std::path::absolute(g).map_err(|e| e.to_string())?,
        None => which("git").ok_or("git not found on PATH; pass --git")?,
    };
    let bash = match &o.bash {
        Some(b) => b.clone(),
        None => find_bash(&git).ok_or("bash not found; pass --bash")?,
    };
    let version = Command::new(&git)
        .arg("version")
        .output()
        .map_err(|e| format!("cannot run {}: {e}", git.display()))?;
    let version = String::from_utf8_lossy(&version.stdout).trim().to_string();
    println!(
        "git:  {} ({version})\nbash: {}\nmode: {}{}\n",
        git.display(),
        bash.display(),
        o.mode.name(),
        if o.strict { " (strict)" } else { "" }
    );

    if o.mode == Mode::Sim {
        // The injected defaults must really take effect on this Git.
        match run_script(&bash, &root.join("premises/selfcheck.sh"), &git, o.mode) {
            Outcome::Pass => {}
            Outcome::Fail(why) | Outcome::Skip(why) => {
                return Err(format!(
                    "sim mode does not work with this Git (needs >= 2.47):\n{why}"
                ));
            }
            Outcome::NotApplicable(_) => unreachable!(),
        }
    }

    let mut jobs = Vec::new();
    if o.premises {
        jobs.extend(collect(&root.join("premises"), Kind::Premise)?);
    }
    if o.fixes {
        jobs.extend(collect(&root.join("premises/fixes"), Kind::Fix)?);
    }
    jobs.retain(|j| {
        o.filters.is_empty() || o.filters.iter().any(|f| j.rule.starts_with(f.as_str()))
    });
    if jobs.is_empty() {
        return Err("no scripts matched".into());
    }

    let results = run_parallel(jobs, &bash, &git, o.mode);
    let (mut pass, mut skip, mut fail, mut na) = (0, 0, 0, 0);
    for (job, outcome, took) in &results {
        let kind = match job.kind {
            Kind::Premise => "premise",
            Kind::Fix => "fix",
        };
        let ms = took.as_millis();
        match outcome {
            Outcome::Pass => {
                pass += 1;
                println!("PASS  {:<6} {kind:<7} {ms:>6} ms", job.rule);
            }
            Outcome::Skip(why) => {
                skip += 1;
                println!("SKIP  {:<6} {kind:<7} {ms:>6} ms  {why}", job.rule);
            }
            Outcome::NotApplicable(why) => {
                na += 1;
                println!("N/A   {:<6} {kind:<7}            {why}", job.rule);
            }
            Outcome::Fail(why) => {
                fail += 1;
                println!("FAIL  {:<6} {kind:<7} {ms:>6} ms", job.rule);
                for line in why.lines() {
                    println!("        {line}");
                }
            }
        }
    }
    println!("\n{pass} passed, {fail} failed, {skip} skipped, {na} n/a");
    Ok(fail == 0 && !(o.strict && skip > 0))
}

fn collect(dir: &Path, kind: Kind) -> Result<Vec<Job>, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut jobs = Vec::new();
    for e in rd.flatten() {
        let path = e.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some((rule, ext)) = name.split_once('.') else {
            continue;
        };
        let is_rule = rule.len() == 5
            && rule.starts_with('G')
            && rule[1..].bytes().all(|b| b.is_ascii_digit());
        if is_rule && (ext == "sh" || (ext == "na" && kind == Kind::Premise)) {
            jobs.push(Job {
                kind,
                rule: rule.to_string(),
                path,
            });
        }
    }
    jobs.sort_by(|a, b| a.rule.cmp(&b.rule));
    Ok(jobs)
}

fn run_parallel(
    jobs: Vec<Job>,
    bash: &Path,
    git: &Path,
    mode: Mode,
) -> Vec<(Job, Outcome, Duration)> {
    let n = jobs.len();
    let queue = Arc::new(Mutex::new(jobs.into_iter().enumerate().collect::<Vec<_>>()));
    let done = Arc::new(Mutex::new(Vec::with_capacity(n)));
    let workers = std::thread::available_parallelism()
        .map_or(4, |p| p.get())
        .min(8);
    std::thread::scope(|s| {
        for _ in 0..workers {
            let (queue, done) = (Arc::clone(&queue), Arc::clone(&done));
            s.spawn(move || {
                loop {
                    let next = queue.lock().expect("queue").pop();
                    let Some((i, job)) = next else { break };
                    let t = Instant::now();
                    let outcome = if job.path.extension().is_some_and(|x| x == "na") {
                        let text = std::fs::read_to_string(&job.path).unwrap_or_default();
                        Outcome::NotApplicable(text.lines().next().unwrap_or("").to_string())
                    } else {
                        run_script(bash, &job.path, git, mode)
                    };
                    done.lock()
                        .expect("done")
                        .push((i, job, outcome, t.elapsed()));
                }
            });
        }
    });
    let mut done = Arc::try_unwrap(done)
        .ok()
        .expect("workers joined")
        .into_inner()
        .expect("done");
    done.sort_by_key(|(i, ..)| *i);
    done.into_iter().map(|(_, j, o, d)| (j, o, d)).collect()
}

/// Forward slashes: Git for Windows' bash and git.exe both accept `C:/...`.
fn slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn run_script(bash: &Path, script: &Path, git: &Path, mode: Mode) -> Outcome {
    let child = Command::new(bash)
        .arg(slash(script))
        .env("GIT", slash(git))
        .env("PREMISE_MODE", mode.name())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return Outcome::Fail(format!("cannot start bash: {e}")),
    };
    // Drain pipes on threads so a chatty script cannot block on a full pipe.
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    let out_t = std::thread::spawn(move || read_all(&mut out));
    let err_t = std::thread::spawn(move || read_all(&mut err));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() > TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Outcome::Fail(format!("wait failed: {e}")),
        }
    };
    let stdout = out_t.join().unwrap_or_default();
    let stderr = err_t.join().unwrap_or_default();
    let Some(status) = status else {
        return Outcome::Fail(format!("timed out after {}s", TIMEOUT.as_secs()));
    };
    match status.code() {
        Some(0) => Outcome::Pass,
        Some(SKIP_EXIT) => Outcome::Skip(
            stdout
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim_start_matches("SKIP: ")
                .to_string(),
        ),
        code => {
            let mut why = tail(&stderr, 12);
            if why.is_empty() {
                why = tail(&stdout, 12);
            }
            Outcome::Fail(format!(
                "exit {}\n{why}",
                code.map_or("signal".into(), |c| c.to_string())
            ))
        }
    }
}

fn read_all(r: &mut impl std::io::Read) -> String {
    let mut buf = Vec::new();
    let _ = r.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in the repo root")
        .to_path_buf()
}

fn which(name: &str) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ""]
    } else {
        &[""]
    };
    std::env::split_paths(&std::env::var_os("PATH")?).find_map(|dir| {
        exts.iter()
            .map(|ext| dir.join(format!("{name}{ext}")))
            .find(|p| p.is_file() && !is_windows_stub(p))
    })
}

/// WindowsApps and System32 `bash.exe` start WSL, which cannot run Windows git.
fn is_windows_stub(p: &Path) -> bool {
    let s = p.to_string_lossy().to_ascii_lowercase();
    cfg!(windows) && (s.contains("\\windowsapps\\") || s.contains("\\system32\\"))
}

fn find_bash(git: &Path) -> Option<PathBuf> {
    if let Some(b) = std::env::var_os("PREMISE_BASH") {
        return Some(b.into());
    }
    if cfg!(windows) {
        // Git for Windows: <root>\cmd\git.exe or <root>\mingw64\bin\git.exe -> <root>\bin\bash.exe
        for anc in git.ancestors().skip(1).take(3) {
            let b = anc.join("bin").join("bash.exe");
            if b.is_file() {
                return Some(b);
            }
        }
    }
    which("bash")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn min_mode_runs_fixes_only() {
        let o = parse(&args("--mode min --all")).unwrap();
        assert!(!o.premises && o.fixes);
    }

    #[test]
    fn filters_are_uppercased_prefixes() {
        let o = parse(&args("g31 G3701 --strict")).unwrap();
        assert_eq!(o.filters, ["G31", "G3701"]);
        assert!(o.strict && o.premises && !o.fixes);
    }

    #[test]
    fn bad_mode_is_an_error() {
        assert!(parse(&args("--mode later")).is_err());
    }

    #[test]
    fn every_premise_file_is_a_rule() {
        let jobs = collect(&repo_root().join("premises"), Kind::Premise).unwrap();
        assert!(jobs.len() >= 20, "premises missing: {}", jobs.len());
        let fixes = collect(&repo_root().join("premises/fixes"), Kind::Fix).unwrap();
        assert!(fixes.iter().all(|j| j.path.extension().unwrap() == "sh"));
    }
}
