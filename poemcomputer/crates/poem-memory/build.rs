//! 链接 `libgit2-sys` 所需的 Windows 系统库。
//!
//! `libgit2-sys` 的 vendored 构建在 MSVC 上并不总是发出 `advapi32`
//! 链接指令，这会在二进制/测试链接阶段表现为 LNK2019
//! （注册表 + CryptoAPI 符号：`RegOpenKeyExW`、
//! `GetNamedSecurityInfoW`、`CryptGenRandom` 等）。

fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rustc-link-lib=advapi32");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
