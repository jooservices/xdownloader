//! Candidate 2: boa_engine 0.22.0 (pure Rust).
use boa_engine::{js_string, native_function::NativeFunction, Context, JsValue, Source};
use trial_common::{Js, Limits, Report};

struct Boa {
    ctx: Context,
}

impl Js for Boa {
    fn eval(&mut self, src: &str) -> Result<String, String> {
        match self.ctx.eval(Source::from_bytes(src)) {
            Ok(v) => v
                .to_string(&mut self.ctx)
                .map(|s| s.to_std_string_escaped())
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn drain(&mut self) {
        let _ = self.ctx.run_jobs();
    }
}

fn build(limits: Limits, with_limits: bool) -> Boa {
    let mut ctx = Context::default();
    if with_limits {
        // The only limits Boa 0.22 offers: loop iterations, recursion depth, VM stack size.
        let rl = ctx.runtime_limits_mut();
        rl.set_loop_iteration_limit(limits.timeout_ms * 1_000); // 1000 iterations per ms is a guess only for the trial
        rl.set_recursion_limit(400);
        rl.set_stack_size_limit((limits.stack_kb * 1024) as usize / 8);
    }
    ctx.register_global_callable(
        js_string!("dnsResolve"),
        1,
        NativeFunction::from_fn_ptr(|_this, args, ctx| {
            let host = args
                .first()
                .map(|v| v.to_string(ctx))
                .transpose()?
                .map(|s| s.to_std_string_escaped())
                .unwrap_or_default();
            Ok(match trial_common::dns_resolve(&host) {
                Some(ip) => JsValue::from(boa_engine::JsString::from(ip.as_str())),
                None => JsValue::null(),
            })
        }),
    )
    .unwrap();
    ctx.register_global_callable(
        js_string!("myIpAddress"),
        0,
        NativeFunction::from_fn_ptr(|_this, _args, _ctx| {
            Ok(JsValue::from(boa_engine::JsString::from(trial_common::my_ip_address().as_str())))
        }),
    )
    .unwrap();
    Boa { ctx }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let scenario = args.get(1).map_or("idle", String::as_str).to_string();
    let limits = Limits::from_args(&args);
    let unlimited = trial_common::has_flag(&args, "--no-limits");
    let report = Report::new("boa", &scenario);
    trial_common::start_watchdog(&report, limits.timeout_ms + 3000, 2 * 1024 * 1024);
    let mut js = build(limits, !unlimited);
    trial_common::run_scenario(&mut js, &report, &scenario);
}
