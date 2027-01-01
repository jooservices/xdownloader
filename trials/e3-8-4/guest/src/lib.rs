//! QuickJS-NG (through rquickjs) compiled to WebAssembly. The host drives it through a tiny ABI:
//! `guest_alloc`, `guest_eval`, `guest_result`, `guest_drain`. The guest imports only
//! `env.host_dns` and `env.host_myip` from the host, plus the WASI functions that the C library needs.
use rquickjs::{CatchResultExt, Context, Function, Runtime};
use std::cell::RefCell;

#[link(wasm_import_module = "env")]
extern "C" {
    fn host_dns(host_ptr: *const u8, host_len: usize, out_ptr: *mut u8, out_cap: usize) -> i32;
    fn host_myip(out_ptr: *mut u8, out_cap: usize) -> i32;
}

struct State {
    ctx: Context,
    result: Vec<u8>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.is_none() {
            *s = Some(init());
        }
        f(s.as_mut().expect("state"))
    })
}

fn init() -> State {
    let rt = Runtime::new().expect("runtime");
    let ctx = Context::full(&rt).expect("context");
    ctx.with(|ctx| {
        let g = ctx.globals();
        g.set(
            "__dns",
            Function::new(ctx.clone(), |host: String| -> String {
                let mut out = [0u8; 64];
                // SAFETY: the host reads `host.len()` bytes and writes at most `out.len()` bytes.
                let n = unsafe { host_dns(host.as_ptr(), host.len(), out.as_mut_ptr(), out.len()) };
                String::from_utf8_lossy(&out[..n.max(0) as usize]).into_owned()
            })
            .unwrap(),
        )
        .unwrap();
        // "not found" is the empty string; PAC scripts expect null (same glue as the native trials).
        ctx.eval::<(), _>("function dnsResolve(h) { var r = __dns(h); return r === '' ? null : r; }").unwrap();
        g.set(
            "myIpAddress",
            Function::new(ctx.clone(), || -> String {
                let mut out = [0u8; 64];
                // SAFETY: the host writes at most `out.len()` bytes.
                let n = unsafe { host_myip(out.as_mut_ptr(), out.len()) };
                String::from_utf8_lossy(&out[..n.max(0) as usize]).into_owned()
            })
            .unwrap(),
        )
        .unwrap();
    });
    // Keep the runtime alive as long as the context: the runtime is a handle to shared state.
    std::mem::forget(rt);
    State { ctx, result: Vec::new() }
}

#[no_mangle]
pub extern "C" fn guest_alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len.max(1));
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

/// Evaluates the script; returns the length of the result (>= 0) or `-(length of the error) - 1`.
/// The text is read with `guest_result`.
#[no_mangle]
pub extern "C" fn guest_eval(ptr: *const u8, len: usize) -> i64 {
    // SAFETY: the host wrote `len` bytes at `ptr` (from guest_alloc) before the call.
    let src = unsafe { std::slice::from_raw_parts(ptr, len) };
    let src = String::from_utf8_lossy(src).into_owned();
    with_state(|st| {
        let out = st.ctx.with(|ctx| -> Result<String, String> {
            let v: rquickjs::Value = ctx.eval(src).catch(&ctx).map_err(|e| e.to_string())?;
            if v.is_undefined() {
                return Ok("undefined".into());
            }
            let s: rquickjs::String = ctx
                .globals()
                .get::<_, Function>("String")
                .and_then(|f| f.call((v,)))
                .catch(&ctx)
                .map_err(|e| e.to_string())?;
            s.to_string().map_err(|e| e.to_string())
        });
        match out {
            Ok(s) => {
                st.result = s.into_bytes();
                st.result.len() as i64
            }
            Err(e) => {
                st.result = e.into_bytes();
                -(st.result.len() as i64) - 1
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn guest_result() -> *const u8 {
    with_state(|st| st.result.as_ptr())
}

#[no_mangle]
pub extern "C" fn guest_drain() {
    with_state(|st| {
        st.ctx.with(|ctx| {
            let _ = ctx.drain_jobs();
        })
    });
}
