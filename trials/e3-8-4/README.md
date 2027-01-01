# Trials of XDWL-188 (E3.8.4)

Throwaway programs that measure the candidates for running PAC scripts. They are not part of the
product workspace and the product never uses them. The decision and every measurement are in
`docs/decisions/e3-8-4.md`.

Build (from this folder; the rust-toolchain.toml of the repository applies):

```sh
# 1. QuickJS as WebAssembly (needs wasi-sdk 35: https://github.com/WebAssembly/wasi-sdk/releases)
WASI_SDK=/path/to/wasi-sdk-35.0-x86_64-linux
rustup target add wasm32-wasip1
(cd guest && CC_wasm32_wasip1=$WASI_SDK/bin/clang CFLAGS_wasm32_wasip1="--sysroot=$WASI_SDK/share/wasi-sysroot" \
  AR_wasm32_wasip1=$WASI_SDK/bin/llvm-ar cargo build --release --target wasm32-wasip1)
# 2. the host programs
cargo build --release
# 3. run everything
./run.sh
```
