# poem-hardening

Release process hardening is applied before application logic starts. Unix uses a constructor; every product release caller must check `may_start_process()` from its real process entry point. Windows has no constructor, while the explicit check on Unix also catches a disabled or failed constructor.

## Purpose

Provides defense-in-depth security measures that run automatically before the main program starts:

- **ptrace protection**: Prevents debugger attachment and memory inspection
- **Core dump disable**: Prevents sensitive data leakage via crash dumps
- **Environment sanitization**: Removes dangerous variables like `LD_PRELOAD`

## Usage

Add to your `Cargo.toml`:

```toml
[dependencies]
poem-hardening = { path = "../poem-hardening" }
```

Unix applies hardening in a constructor. Product executables must still check the startup gate before application logic on every platform:

```rust
fn main() {
    if !poem_hardening::may_start_process() {
        std::process::exit(1);
    }
    // Your application code here
}
```

## Platform Support

| Platform | Hardening Measures |
|----------|-------------------|
| Linux | `PR_SET_DUMPABLE=0`, `PR_SET_NO_NEW_PRIVS`, `RLIMIT_CORE=0`; failure of a required call terminates startup |
| macOS | `PT_DENY_ATTACH`, `RLIMIT_CORE=0`; failure of a required call terminates startup |
| Windows | DEP and ASLR mitigation policies are attempted when `is_hardened()` is called; `may_start_process()` must be checked before application startup |

## Testing

Disable hardening for testing:

```bash
export POEM_DISABLE_HARDENING=1
cargo test
```

## Security Guarantees

- Unix release builds apply hardening in a constructor before `main()`.
- Release executables must check `may_start_process()` at their real entry point on every platform. Unix has a constructor, but the result must still be checked because `POEM_DISABLE_HARDENING` can make it return `false`; Windows has no constructor and depends on the explicit call.
- Linux/macOS fail closed if mandatory process protections cannot be applied. All release launchers also check the result, so a disabled or failed Unix constructor cannot silently continue. Windows reports incomplete protection so the executable can refuse to continue.
- Debug builds and builds with `POEM_DISABLE_HARDENING` skip process hardening. Product release launchers refuse to continue when this leaves hardening incomplete.

## Verification

Check if hardening was applied:

```rust
if poem_hardening::may_start_process() {
    println!("Process is hardened");
}
```

## License

MIT
