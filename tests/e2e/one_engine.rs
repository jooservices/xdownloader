//! The command line and browser host race to find the only engine of their isolated home.
pub mod support;

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::{World, build_program, engine_program};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

fn process_system() -> System {
    let mut system = System::new().expect("read system processes");
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::everything().without_tasks(),
    );
    system
}

struct EngineCleanup {
    home: std::path::PathBuf,
}

struct ChildCleanup(Option<Child>);

impl ChildCleanup {
    fn new(child: Child) -> Self {
        Self(Some(child))
    }

    fn child(&mut self) -> &mut Child {
        self.0.as_mut().expect("a running client")
    }

    fn wait_with_output(mut self) -> std::io::Result<std::process::Output> {
        self.0.take().expect("a running client").wait_with_output()
    }
}

impl Drop for ChildCleanup {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl EngineCleanup {
    fn new(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
        }
    }
}

impl Drop for EngineCleanup {
    fn drop(&mut self) {
        let pids = engines_for_home(&self.home);
        if pids.is_empty() {
            return;
        }
        let mut system = process_system();
        for pid in pids {
            if let Some(engine) = system.process(Pid::from_u32(pid)) {
                engine.kill();
            }
        }
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            system.refresh_processes_specifics(
                ProcessesToUpdate::All,
                true,
                ProcessRefreshKind::everything().without_tasks(),
            );
            if engines_for_home(&self.home).is_empty() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn engine_pid(home: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(home.join("engine.json")).ok()?;
    let json: Value = serde_json::from_str(&text).ok()?;
    u32::try_from(json["pid"].as_u64()?).ok()
}

fn process_uses_home(process: &sysinfo::Process, home: &Path) -> bool {
    process
        .cmd()
        .windows(2)
        .any(|args| args[0] == OsStr::new("--home") && args[1] == home.as_os_str())
}

fn engines_for_home(home: &Path) -> Vec<u32> {
    let system = process_system();
    let name = format!("xdownloader{}", std::env::consts::EXE_SUFFIX);
    system
        .processes()
        .iter()
        .filter(|(_, process)| {
            process.exe().and_then(Path::file_name) == Some(OsStr::new(&name))
                && process_uses_home(process, home)
        })
        .map(|(pid, _)| pid.as_u32())
        .collect()
}

fn configure(command: &mut Command, world: &World) {
    let user = world.user_home();
    command
        .env("XDOWNLOADER_HOME", world.home())
        .env("HOME", &user)
        .env("USERPROFILE", &user)
        .env("XDG_DOWNLOAD_DIR", world.downloads());
}

fn start_gap(left: Instant, right: Instant) -> Duration {
    if left < right {
        right.duration_since(left)
    } else {
        left.duration_since(right)
    }
}

fn launch_together(mut cli: Command, mut host: Command) -> (ChildCleanup, ChildCleanup) {
    let gate = Arc::new(Barrier::new(3));
    let cli_gate = Arc::clone(&gate);
    let cli_start = std::thread::spawn(move || {
        cli_gate.wait();
        let at = Instant::now();
        (at, ChildCleanup::new(cli.spawn().expect("start xdl list")))
    });
    let host_gate = Arc::clone(&gate);
    let host_start = std::thread::spawn(move || {
        host_gate.wait();
        let at = Instant::now();
        (
            at,
            ChildCleanup::new(host.spawn().expect("start browser host")),
        )
    });
    gate.wait();
    let (cli_at, cli) = cli_start.join().expect("xdl launch thread");
    let (host_at, host) = host_start.join().expect("host launch thread");
    let gap = start_gap(cli_at, host_at);
    assert!(
        gap < Duration::from_millis(10),
        "clients started {gap:?} apart"
    );
    (cli, host)
}

fn write_frame(output: &mut impl Write, message: &Value) {
    let bytes = message.to_string();
    let size = u32::try_from(bytes.len()).expect("a short host message");
    output
        .write_all(&size.to_ne_bytes())
        .expect("write host message length");
    output
        .write_all(bytes.as_bytes())
        .expect("write host message");
    output.flush().expect("flush host message");
}

fn read_frame(input: &mut impl Read) -> Value {
    let mut head = [0; 4];
    input.read_exact(&mut head).expect("read host frame length");
    let mut bytes = vec![0; u32::from_ne_bytes(head) as usize];
    input.read_exact(&mut bytes).expect("read host frame");
    serde_json::from_slice(&bytes).expect("decode host answer")
}

fn call_health(host: &mut ChildCleanup) -> Value {
    let host = host.child();
    let mut input = host.stdin.take().expect("browser host stdin");
    let output = host.stdout.as_mut().expect("browser host stdout");
    write_frame(&mut input, &json!({"type": "hello", "version": 1}));
    assert_eq!(read_frame(output)["type"], "hello");
    write_frame(
        &mut input,
        &json!({"type": "call", "id": 1, "method": "GET", "path": "/health"}),
    );
    let answer = read_frame(output);
    drop(input);
    answer
}

#[tokio::test]
async fn two_clients_start_one_engine() {
    let world = World::new().await;
    let _cleanup = EngineCleanup::new(&world.home());
    assert!(engines_for_home(&world.home()).is_empty());
    assert!(!world.home().join("engine.json").exists());
    let _engine = engine_program();
    let host_program = build_program("xdownloader-host", "xd-browser-host");
    let mut cli = Command::new(env!("CARGO_BIN_EXE_xdl"));
    cli.arg("list")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure(&mut cli, &world);
    let mut host = Command::new(host_program);
    host.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure(&mut host, &world);

    let (cli, mut host) = launch_together(cli, host);
    let browser = call_health(&mut host);
    let cli_output = cli.wait_with_output().expect("wait for xdl list");
    let host_output = host.wait_with_output().expect("wait for browser host");
    assert!(
        cli_output.status.success(),
        "{}",
        String::from_utf8_lossy(&cli_output.stderr)
    );
    assert!(
        host_output.status.success(),
        "{}",
        String::from_utf8_lossy(&host_output.stderr)
    );
    assert_eq!(browser["type"], "reply");
    assert_eq!(browser["status"], 200);
    assert_eq!(browser["body"]["status"], "ready");

    let pid = engine_pid(&world.home()).expect("engine.json has the running engine");
    assert_eq!(engines_for_home(&world.home()), vec![pid]);
}

#[tokio::test]
async fn a_killed_engine_does_not_block_the_next() {
    let mut world = World::new().await;
    let _cleanup = EngineCleanup::new(&world.home());
    world.start_engine().await;
    let old_pid = engine_pid(&world.home()).expect("engine.json has the first engine");
    world.kill_engine().await;
    assert!(engines_for_home(&world.home()).is_empty());
    assert!(world.home().join("engine.lock").exists());
    assert!(world.home().join("engine.json").exists());

    let run = world.xdl(&["list"]).await;
    assert_eq!(run.code, 0, "{}", run.err);
    let new_pid = engine_pid(&world.home()).expect("engine.json has the restarted engine");
    assert_ne!(new_pid, old_pid);
    assert_eq!(engines_for_home(&world.home()), vec![new_pid]);
}
