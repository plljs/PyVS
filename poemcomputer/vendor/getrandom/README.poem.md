# Poem Windows sandbox compatibility patch

Base: unmodified getrandom 0.2.17 registry sources, MIT OR Apache-2.0.
Published crate SHA-256:
`ff2abc00be7fca6ebc474524697ae276ad847ad0a6b3faa4bcb027e9a4614ad0`.

Poem's Rust workspace targets Windows 10 or later. The desktop worker must start
under its AppContainer and unique WRITE_RESTRICTED token. The original backend's
static bcrypt.dll import fails during DLL initialization before worker code runs.

`src/windows_process_prng.rs` backports the ProcessPrng binding from getrandom
0.3.4 (`src/backends/windows.rs`), under the same upstream licenses. It uses the
Windows system CSPRNG in bcryptprimitives.dll, without opening crypto devices,
changing system ACLs, using shared restricting SIDs, or retrying with host rights.
Unlike the upstream debug assertion, a false return explicitly returns an error
so uninitialized bytes can never be reported as successfully filled.

The public 0.2 API, other platform backends, and legacy `target_vendor = "win7"`
backend remain unchanged. This patch requires the workspace's Rust toolchain
(raw-dylib support) and makes no Windows 8 compatibility claim. Remove it when
dependencies no longer require the BCrypt-based getrandom 0.2 backend.

Primary references:

- https://github.com/rust-random/getrandom/blob/v0.3.4/src/backends/windows.rs
- https://learn.microsoft.com/en-us/windows/win32/seccng/processprng

Validation: the Windows stdio native regression (including direct random fills
inside the restricted child), WASI read-only preopen tests, real guest HTTP ABI
test, and a guest `random_get` call. The upstream `normal` tests are included in
`windows_metadata` and can be run with:

```powershell
cargo test -p poem-sandbox --test windows_metadata rng_upstream -- --test-threads=1
cargo test -p poem-plugins --lib wasm::tests -- --test-threads=1
```
