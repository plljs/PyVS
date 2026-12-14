//! Compile a development WAT fixture without installing an external toolchain.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 2 {
        return Err("usage: compile_wat <source.wat> <output.wasm>".into());
    }
    let bytes = wat::parse_file(&args[0])?;
    std::fs::write(&args[1], bytes)?;
    Ok(())
}
