//! The command line and browser host race to find the only engine of their isolated home.
pub mod support;

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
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

    fn wait(mut self) -> io::Result<ExitStatus> {
        self.0.take().expect("a running client").wait()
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

fn launch_together(mut cli: Command, mut host: Command) -> (ChildCleanup, ChildCleanup) {
    let gate = Arc::new(Barrier::new(3));
    let cli_gate = Arc::clone(&gate);
    let cli_start = std::thread::spawn(move || {
        cli_gate.wait();
        ChildCleanup::new(cli.spawn().expect("start xdl list"))
    });
    let host_gate = Arc::clone(&gate);
    let host_start = std::thread::spawn(move || {
        host_gate.wait();
        ChildCleanup::new(host.spawn().expect("start browser host"))
    });
    gate.wait();
    let cli = cli_start.join().expect("xdl launch thread");
    let host = host_start.join().expect("host launch thread");
    (cli, host)
}

fn xdl_list_command(world: &World, name: &str) -> (Command, PathBuf, PathBuf) {
    let stdout = world.home().join(format!("{name}.stdout"));
    let stderr = world.home().join(format!("{name}.stderr"));
    let mut cli = Command::new(env!("CARGO_BIN_EXE_xdl"));
    cli.arg("list")
        .stdin(Stdio::null())
        .stdout(Stdio::from(
            File::create(&stdout).expect("create xdl stdout file"),
        ))
        .stderr(Stdio::from(
            File::create(&stderr).expect("create xdl stderr file"),
        ));
    configure(&mut cli, world);
    (cli, stdout, stderr)
}

fn read_output(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read process output file")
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
    let (cli, cli_stdout, cli_stderr) = xdl_list_command(&world, "two-clients-xdl");
    let host_stderr = world.home().join("two-clients-host.stderr");
    let mut host = Command::new(host_program);
    host.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(
            File::create(&host_stderr).expect("create host stderr file"),
        ));
    configure(&mut host, &world);

    let (cli, mut host) = launch_together(cli, host);
    let browser = call_health(&mut host);
    let host_status = host.wait().expect("wait for browser host");
    let cli_status = cli.wait().expect("wait for xdl list");
    let cli_out = read_output(&cli_stdout);
    let cli_err = read_output(&cli_stderr);
    let host_err = read_output(&host_stderr);
    assert!(cli_status.success(), "{cli_err}");
    assert!(host_status.success(), "{host_err}");
    assert!(
        cli_out.is_empty(),
        "expected an empty list, got {cli_out:?}"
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

    let (mut cli, cli_stdout, cli_stderr) = xdl_list_command(&world, "restart-xdl");
    let mut child = cli.spawn().expect("start xdl list after engine death");
    let status = child.wait().expect("wait for xdl list after engine death");
    let cli_out = read_output(&cli_stdout);
    let cli_err = read_output(&cli_stderr);
    assert!(status.success(), "stdout: {cli_out}\nstderr: {cli_err}");
    let new_pid = engine_pid(&world.home()).expect("engine.json has the restarted engine");
    assert_ne!(new_pid, old_pid);
    assert_eq!(engines_for_home(&world.home()), vec![new_pid]);
}
