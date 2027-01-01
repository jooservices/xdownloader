//! Candidate 3a: QuickJS-NG compiled to wasm32-wasip1, run under wasmtime 52.0.1 (Cranelift JIT).
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use trial_common::{Js, Limits, Report};
use wasmtime::{Caller, Config, Engine, Instance, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

const GUEST: &[u8] = include_bytes!("../../guest/target/wasm32-wasip1/release/pac_guest.wasm");

struct Host {
    limits: StoreLimits,
}

struct Guest {
    store: Store<Host>,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    eval: TypedFunc<(u32, u32), i64>,
    result: TypedFunc<(), u32>,
    drain: TypedFunc<(), ()>,
    timeout_ms: u64,
    /// Deadline of the running call in microseconds after `origin`; the ticker thread reads it.
    deadline_us: Arc<AtomicU64>,
    origin: Instant,
}

fn write_out(caller: &mut Caller<'_, Host>, ptr: u32, cap: u32, text: &str) -> i32 {
    let mem = caller.get_export("memory").and_then(|e| e.into_memory()).expect("memory");
    let bytes = text.as_bytes();
    if bytes.len() as u32 > cap {
        return -1;
    }
    mem.write(caller, ptr as usize, bytes).map_or(-1, |_| bytes.len() as i32)
}

fn linker(engine: &Engine) -> Linker<Host> {
    let mut l: Linker<Host> = Linker::new(engine);
    l.func_wrap("env", "host_dns", |mut c: Caller<'_, Host>, hp: u32, hl: u32, op: u32, oc: u32| -> i32 {
        let mem = c.get_export("memory").and_then(|e| e.into_memory()).expect("memory");
        let mut buf = vec![0u8; hl as usize];
        if mem.read(&c, hp as usize, &mut buf).is_err() {
            return -1;
        }
        match trial_common::dns_resolve(&String::from_utf8_lossy(&buf)) {
            Some(ip) => write_out(&mut c, op, oc, &ip),
            None => -1,
        }
    })
    .unwrap();
    l.func_wrap("env", "host_myip", |mut c: Caller<'_, Host>, op: u32, oc: u32| -> i32 {
        write_out(&mut c, op, oc, &trial_common::my_ip_address())
    })
    .unwrap();
    // WASI: the guest gets a clock, random bytes and nothing else. No file, no socket, no environment.
    let w = "wasi_snapshot_preview1";
    l.func_wrap(w, "environ_sizes_get", |mut c: Caller<'_, Host>, a: u32, b: u32| -> i32 {
        let mem = c.get_export("memory").and_then(|e| e.into_memory()).expect("memory");
        let _ = mem.write(&mut c, a as usize, &0u32.to_le_bytes());
        let _ = mem.write(&mut c, b as usize, &0u32.to_le_bytes());
        0
    })
    .unwrap();
    l.func_wrap(w, "environ_get", |_a: u32, _b: u32| -> i32 { 0 }).unwrap();
    l.func_wrap(w, "clock_time_get", |mut c: Caller<'_, Host>, _id: u32, _prec: u64, out: u32| -> i32 {
        let ns = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        let mem = c.get_export("memory").and_then(|e| e.into_memory()).expect("memory");
        let _ = mem.write(&mut c, out as usize, &ns.to_le_bytes());
        0
    })
    .unwrap();
    l.func_wrap(w, "random_get", |mut c: Caller<'_, Host>, p: u32, n: u32| -> i32 {
        let mem = c.get_export("memory").and_then(|e| e.into_memory()).expect("memory");
        let mut x = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.subsec_nanos() as u64 | 1);
        let buf: Vec<u8> = (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect();
        let _ = mem.write(&mut c, p as usize, &buf);
        0
    })
    .unwrap();
    l.func_wrap(w, "fd_close", |_a: u32| -> i32 { 8 }).unwrap(); // EBADF
    l.func_wrap(w, "fd_fdstat_get", |_a: u32, _b: u32| -> i32 { 8 }).unwrap();
    l.func_wrap(w, "fd_seek", |_a: u32, _b: i64, _c: u32, _d: u32| -> i32 { 8 }).unwrap();
    l.func_wrap(w, "fd_write", |_a: u32, _b: u32, _c: u32, _d: u32| -> i32 { 8 }).unwrap();
    l.func_wrap(w, "proc_exit", |_code: u32| -> wasmtime::Result<()> { Err(wasmtime::Error::msg("guest called proc_exit")) }).unwrap();
    l
}

fn build(limits: Limits, with_limits: bool) -> Guest {
    let mut cfg = Config::new();
    cfg.epoch_interruption(true);
    if with_limits {
        cfg.max_wasm_stack((limits.stack_kb * 1024) as usize);
    }
    let engine = Engine::new(&cfg).expect("engine");
    let module = Module::new(&engine, GUEST).expect("module");
    let mut builder = StoreLimitsBuilder::new();
    if with_limits {
        builder = builder.memory_size((limits.mem_mb * 1024 * 1024) as usize);
    }
    let mut store = Store::new(&engine, Host { limits: builder.build() });
    store.limiter(|h| &mut h.limits);
    // The epoch deadline is one tick. A ticker thread checks the wall clock every millisecond and
    // increments the epoch once when the deadline of the running call has passed, so the limit is
    // wall-clock time and does not depend on how accurate a 1 ms sleep is on the system.
    store.set_epoch_deadline(1);
    store.epoch_deadline_trap();
    let origin = Instant::now();
    let deadline_us = Arc::new(AtomicU64::new(u64::MAX));
    let (e2, d2) = (engine.clone(), deadline_us.clone());
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(1));
        if origin.elapsed().as_micros() as u64 >= d2.load(Ordering::Relaxed) {
            d2.store(u64::MAX, Ordering::Relaxed);
            e2.increment_epoch();
        }
    });
    let inst: Instance = linker(&engine).instantiate(&mut store, &module).expect("instantiate");
    let memory = inst.get_memory(&mut store, "memory").expect("memory");
    Guest {
        alloc: inst.get_typed_func(&mut store, "guest_alloc").unwrap(),
        eval: inst.get_typed_func(&mut store, "guest_eval").unwrap(),
        result: inst.get_typed_func(&mut store, "guest_result").unwrap(),
        drain: inst.get_typed_func(&mut store, "guest_drain").unwrap(),
        memory,
        store,
        timeout_ms: if with_limits { limits.timeout_ms } else { u64::MAX / 4_000 },
        deadline_us,
        origin,
    }
}

impl Guest {
    /// Starts the time limit of the next call of the guest.
    fn arm(&mut self) {
        self.deadline_us.store(u64::MAX, Ordering::Relaxed);
        self.store.set_epoch_deadline(1);
        self.store.epoch_deadline_trap();
        let now = self.origin.elapsed().as_micros() as u64;
        self.deadline_us.store(now.saturating_add(self.timeout_ms.saturating_mul(1000)), Ordering::Relaxed);
    }
}

impl Js for Guest {
    fn eval(&mut self, src: &str) -> Result<String, String> {
        self.arm();
        let ptr = self.alloc.call(&mut self.store, src.len() as u32).map_err(|e| e.to_string())?;
        self.memory.write(&mut self.store, ptr as usize, src.as_bytes()).map_err(|e| e.to_string())?;
        let n = self.eval.call(&mut self.store, (ptr, src.len() as u32)).map_err(|e| format!("trap: {}", e.root_cause().to_string()))?;
        let len = if n >= 0 { n } else { -n - 1 } as usize;
        let rptr = self.result.call(&mut self.store, ()).map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; len];
        self.memory.read(&self.store, rptr as usize, &mut buf).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&buf).into_owned();
        if n >= 0 { Ok(text) } else { Err(text) }
    }

    fn drain(&mut self) {
        self.arm();
        let _ = self.drain.call(&mut self.store, ());
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let scenario = args.get(1).map_or("idle", String::as_str).to_string();
    let limits = Limits::from_args(&args);
    let unlimited = trial_common::has_flag(&args, "--no-limits");
    let report = Report::new("wasm-quickjs/wasmtime", &scenario);
    trial_common::start_watchdog(&report, limits.timeout_ms + 3000, 2 * 1024 * 1024);
    let mut js = build(limits, !unlimited);
    trial_common::run_scenario(&mut js, &report, &scenario);
}
