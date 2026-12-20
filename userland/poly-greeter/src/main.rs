//! Thin cross-platform entry point for `poly-greeter`.
//!
//! All session discovery, password verification, quick-switch handoff logic,
//! shared-prefs syncing, and login UI state live in `lib.rs` so they are
//! fully host-testable without a compositor or root filesystem.

use poly_greeter::{GreeterAction, GreeterBackend, GreeterSupervisor, LaunchOutcome};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

/// Host filesystem backend rooted at `root` (defaults to `/` on Linux or `.` if overridden).
struct StdBackend {
    root: PathBuf,
}

impl StdBackend {
    fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn resolve(&self, posix_path: &str) -> PathBuf {
        let rel = posix_path.trim_start_matches('/');
        if rel.is_empty() { self.root.clone() } else { self.root.join(rel) }
    }
}

impl GreeterBackend for StdBackend {
    fn read_file(&self, path: &str) -> Option<String> {
        fs::read_to_string(self.resolve(path)).ok()
    }

    fn write_file(&mut self, path: &str, content: &str, _mode: u32) -> Result<(), String> {
        let target = self.resolve(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create_dir_all {}: {e}", parent.display()))?;
        }
        fs::write(&target, content).map_err(|e| format!("write {}: {e}", target.display()))
    }

    fn remove_file(&mut self, path: &str) -> Result<(), String> {
        let target = self.resolve(path);
        if target.exists() {
            fs::remove_file(&target).map_err(|e| format!("remove {}: {e}", target.display()))?;
        }
        Ok(())
    }

    fn read_desktop_dir(&self, dir: &str) -> Vec<(String, String)> {
        let target = self.resolve(dir);
        let Ok(read_dir) = fs::read_dir(&target) else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        for item in read_dir.flatten() {
            let path = item.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            if let (Some(name), Ok(content)) = (path.file_name().and_then(|n| n.to_str()), fs::read_to_string(&path)) {
                entries.push((name.to_string(), content));
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries
    }

    fn now_ns(&self) -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0)
    }
}

struct CliArgs {
    root: PathBuf,
    check_switch: bool,
    session: Option<String>,
    user: Option<String>,
    password_env: Option<String>,
    session_id: String,
    dry_run: bool,
}

fn parse_args() -> Result<CliArgs, String> {
    let mut root = PathBuf::from(Path::new("/"));
    let mut check_switch = true;
    let mut session = None;
    let mut user = None;
    let mut password_env = None;
    let mut session_id = String::from("1");
    let mut dry_run = false;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--root" => {
                let val = args.next().ok_or_else(|| String::from("--root requires a directory path"))?;
                root = PathBuf::from(val);
            }
            "--no-switch" => check_switch = false,
            "--session" => {
                session = Some(args.next().ok_or_else(|| String::from("--session requires a session id"))?);
            }
            "--user" => {
                user = Some(args.next().ok_or_else(|| String::from("--user requires a username"))?);
            }
            "--password-env" => {
                password_env =
                    Some(args.next().ok_or_else(|| String::from("--password-env requires an env var name"))?);
            }
            "--session-id" => {
                session_id = args.next().ok_or_else(|| String::from("--session-id requires an id"))?;
            }
            "--dry-run" => dry_run = true,
            "--help" | "-h" => {
                println!(
                    "poly-greeter — Poly login screen & desktop session supervisor\n\
                     Usage: poly-greeter [--root DIR] [--no-switch] [--user NAME] [--session ID]\n\
                                         [--password-env VAR] [--session-id ID] [--dry-run]"
                );
                return Err(String::new());
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    Ok(CliArgs { root, check_switch, session, user, password_env, session_id, dry_run })
}

fn exec_launch(outcome: &LaunchOutcome, dry_run: bool) -> Result<(), String> {
    let spec = &outcome.launch_spec;
    println!(
        "Launching {} for {} (uid={}, gid={}, groups={:?}, quick_switch={}, cgroup={}, seat={}, vt={})",
        spec.desktop_id,
        outcome.user,
        spec.uid,
        spec.gid,
        spec.supplementary_gids,
        outcome.via_quick_switch,
        spec.cgroup_path,
        spec.seat,
        spec.vtnr
    );
    println!("  argv: {:?}", spec.argv);
    for (k, v) in &spec.env {
        println!("  env: {k}={v}");
    }
    if dry_run {
        return Ok(());
    }
    let (program, args) = spec.argv.split_first().ok_or_else(|| String::from("empty LaunchSpec argv"))?;
    let mut cmd = Command::new(program);
    cmd.args(args);
    cmd.env_clear();
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    let status = cmd.status().map_err(|e| format!("failed to spawn {program}: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("session exited with status {status}")) }
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(msg) if msg.is_empty() => return ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("poly-greeter: {msg}");
            return ExitCode::FAILURE;
        }
    };

    let mut backend = StdBackend::new(args.root);
    let mut supervisor = GreeterSupervisor::load(&backend);

    if args.check_switch {
        match supervisor.try_quick_switch(&mut backend, None, &args.session_id) {
            Ok(Some(outcome)) => {
                return match exec_launch(&outcome, args.dry_run) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => {
                        eprintln!("poly-greeter: {e}");
                        ExitCode::FAILURE
                    }
                };
            }
            Ok(None) => {}
            Err(err) => {
                eprintln!("poly-greeter: quick-switch rejected: {err:?}; falling back to interactive login");
            }
        }
    }

    if let Some(target_user) = args.user
        && let Some(idx) = supervisor.form.chooser.users.iter().position(|u| u.name == target_user)
    {
        supervisor.form.apply(GreeterAction::SelectUser(idx));
    }
    if let Some(target_session) = args.session {
        supervisor.form.apply(GreeterAction::SelectSession(target_session));
    }

    if let Some(var_name) = args.password_env {
        let password = env::var(&var_name).unwrap_or_default();
        supervisor.form.set_password(password);
        return match supervisor.submit_interactive_login(&mut backend, &args.session_id) {
            Ok(outcome) => match exec_launch(&outcome, args.dry_run) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("poly-greeter: {e}");
                    ExitCode::FAILURE
                }
            },
            Err(err) => {
                eprintln!("poly-greeter: login failed: {err:?}");
                ExitCode::FAILURE
            }
        };
    }

    print!("{}", supervisor.form.render_text_summary());
    ExitCode::SUCCESS
}
