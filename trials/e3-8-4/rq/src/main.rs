//! Candidate 1: rquickjs 0.15.0 (QuickJS-NG through C bindings).
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rquickjs::{CatchResultExt, Context, Function, Runtime};
use trial_common::{Js, Limits, Report};

struct Rq {
    ctx: Context,
}

impl Js for Rq {
    fn eval(&mut self, src: &str) -> Result<String, String> {
        self.ctx.with(|ctx| {
            let v: rquickjs::Value = ctx.eval(src).catch(&ctx).map_err(|e| e.to_string())?;
            if v.is_undefined() {
                return Ok("undefined".to_string());
            }
            let s: rquickjs::String = ctx
                .globals()
                .get::<_, Function>("String")
                .and_then(|f| f.call((v,)))
                .catch(&ctx)
                .map_err(|e| e.to_string())?;
            s.to_string().map_err(|e| e.to_string())
        })
    }

    fn drain(&mut self) {
        self.ctx.with(|ctx| { let _ = ctx.drain_jobs(); });
    }
}

fn build(limits: Limits, with_limits: bool) -> Rq {
    let rt = Runtime::new().expect("runtime");
    if with_limits {
        rt.set_memory_limit((limits.mem_mb * 1024 * 1024) as usize);
        rt.set_max_stack_size((limits.stack_kb * 1024) as usize);
        let deadline = Instant::now() + Duration::from_millis(limits.timeout_ms);
        let stop = Arc::new(AtomicBool::new(false));
        rt.set_interrupt_handler(Some(Box::new(move || {
            let over = Instant::now() >= deadline;
            stop.store(over, Ordering::Relaxed);
            over
        })));
    }
    // Context::full = every standard intrinsic (Date, RegExp, JSON, Promise, eval, ...), and nothing of
    // the host: no std/os modules, no console, no timers.
    let ctx = Context::full(&rt).expect("context");
    ctx.with(|ctx| {
        let g = ctx.globals();
        g.set(
            "__dns",
            Function::new(ctx.clone(), |host: String| trial_common::dns_resolve(&host).unwrap_or_default()).unwrap(),
        )
        .unwrap();
        ctx.eval::<(), _>(trial_common::DNS_GLUE_JS).unwrap();
        g.set("myIpAddress", Function::new(ctx.clone(), trial_common::my_ip_address).unwrap())
            .unwrap();
    });
    Rq { ctx }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let scenario = args.get(1).map_or("idle", String::as_str).to_string();
    let limits = Limits::from_args(&args);
    let unlimited = trial_common::has_flag(&args, "--no-limits");
    let report = Report::new("rquickjs", &scenario);
    trial_common::start_watchdog(&report, limits.timeout_ms + 3000, 2 * 1024 * 1024);
    let mut js = build(limits, !unlimited);
    trial_common::run_scenario(&mut js, &report, &scenario);
}
