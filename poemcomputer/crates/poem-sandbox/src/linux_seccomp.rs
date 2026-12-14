use std::io;

const BPF_LD_W_ABS: u16 = 0x20;
const BPF_JMP_JEQ_K: u16 = 0x15;
const BPF_JMP_JGE_K: u16 = 0x35;
const BPF_RET_K: u16 = 0x06;
const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
const SECCOMP_DATA_NR_OFFSET: u32 = 0;
const SECCOMP_DATA_ARCH_OFFSET: u32 = 4;
const X32_SYSCALL_BIT: u32 = 0x4000_0000;

fn audit_architecture() -> Result<u32, String> {
    #[cfg(target_arch = "x86_64")]
    {
        Ok(0xc000_003e)
    }
    #[cfg(target_arch = "aarch64")]
    {
        Ok(0xc000_00b7)
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        Err("seccomp BPF network policy has no audited architecture constant".to_string())
    }
}

fn no_network_filter() -> Result<Vec<libc::sock_filter>, String> {
    let architecture = audit_architecture()?;
    let mut filter = vec![
        libc::sock_filter {
            code: BPF_LD_W_ABS,
            jt: 0,
            jf: 0,
            k: SECCOMP_DATA_ARCH_OFFSET,
        },
        libc::sock_filter {
            code: BPF_JMP_JEQ_K,
            jt: 1,
            jf: 0,
            k: architecture,
        },
        libc::sock_filter {
            code: BPF_RET_K,
            jt: 0,
            jf: 0,
            k: SECCOMP_RET_KILL_PROCESS,
        },
        libc::sock_filter {
            code: BPF_LD_W_ABS,
            jt: 0,
            jf: 0,
            k: SECCOMP_DATA_NR_OFFSET,
        },
        libc::sock_filter {
            code: BPF_JMP_JGE_K,
            jt: 0,
            jf: 1,
            k: X32_SYSCALL_BIT,
        },
        libc::sock_filter {
            code: BPF_RET_K,
            jt: 0,
            jf: 0,
            k: SECCOMP_RET_KILL_PROCESS,
        },
    ];
    for syscall in [
        libc::SYS_socket,
        libc::SYS_socketpair,
        libc::SYS_connect,
        libc::SYS_bind,
        libc::SYS_listen,
        libc::SYS_accept,
        libc::SYS_accept4,
        libc::SYS_sendto,
        libc::SYS_recvfrom,
    ] {
        filter.push(libc::sock_filter {
            code: BPF_JMP_JEQ_K,
            jt: 0,
            jf: 1,
            k: syscall as u32,
        });
        filter.push(libc::sock_filter {
            code: BPF_RET_K,
            jt: 0,
            jf: 0,
            k: SECCOMP_RET_ERRNO | libc::EPERM as u32,
        });
    }
    filter.push(libc::sock_filter {
        code: BPF_RET_K,
        jt: 0,
        jf: 0,
        k: SECCOMP_RET_ALLOW,
    });
    Ok(filter)
}

pub(crate) fn install_no_network_filter() -> Result<(), String> {
    let filter = no_network_filter()?;
    let program = libc::sock_fprog {
        len: filter
            .len()
            .try_into()
            .map_err(|_| "seccomp filter exceeds u16 instruction limit".to_string())?,
        filter: filter.as_ptr() as *mut libc::sock_filter,
    };
    unsafe {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(format!(
                "PR_SET_NO_NEW_PRIVS failed: {}",
                io::Error::last_os_error()
            ));
        }
        if libc::prctl(
            libc::PR_SET_SECCOMP,
            libc::SECCOMP_MODE_FILTER,
            &program as *const libc::sock_fprog,
        ) != 0
        {
            return Err(format!(
                "PR_SET_SECCOMP failed: {}",
                io::Error::last_os_error()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    const CHILD_MARKER: &str = "POEM_SECCOMP_CHILD_PROBE";

    fn run_child(test_name: &str) {
        let status = Command::new(std::env::current_exe().expect("current test executable"))
            .arg("--exact")
            .arg(test_name)
            .env(CHILD_MARKER, "1")
            .status()
            .expect("spawn seccomp child probe");
        assert!(status.success(), "seccomp child probe failed: {status}");
    }

    #[test]
    fn no_network_filter_ends_with_allow_rule() {
        let filter = no_network_filter().expect("supported architecture");
        assert_eq!(filter.last().unwrap().k, SECCOMP_RET_ALLOW);
        assert!(filter.len() >= 25);
    }

    #[test]
    fn no_network_filter_blocks_socket_creation_in_child() {
        run_child("linux_seccomp::tests::seccomp_child_socket_probe");
    }

    #[test]
    fn no_network_filter_keeps_regular_file_reads_available_in_child() {
        run_child("linux_seccomp::tests::seccomp_child_regular_file_probe");
    }

    #[test]
    fn seccomp_child_socket_probe() {
        if std::env::var_os(CHILD_MARKER).is_none() {
            return;
        }
        install_no_network_filter().expect("install no-network seccomp filter");
        unsafe {
            let socket = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
            assert_eq!(socket, -1, "socket creation escaped no-network filter");
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::EPERM)
            );
        }
    }

    #[test]
    fn seccomp_child_regular_file_probe() {
        if std::env::var_os(CHILD_MARKER).is_none() {
            return;
        }
        install_no_network_filter().expect("install no-network seccomp filter");
        let executable = std::env::current_exe().expect("current test executable");
        assert!(
            std::fs::metadata(executable)
                .expect("read executable metadata")
                .is_file()
        );
    }
}

/// BPF 字节码快照测试。
///
/// 验证 `no_network_filter()` 生成的 sock_filter 序列在特定架构下匹配
/// 预期字节码。对齐 Codex `landlock_tests.rs` 的快照测试思路：将 BPF
/// 程序视为编译产物，对其指令序列做 golden-file 断言，任何 syscall
/// 列表或架构常量的改动都会显式反映在快照 diff 中。
///
/// 这些测试只在 Linux 上有意义（依赖 `libc::sock_filter` 与网络 syscall
/// 常量），非 Linux 平台被 `#[cfg(target_os = "linux")]` 跳过。
#[cfg(all(test, target_os = "linux"))]
mod snapshot_tests {
    use super::*;

    /// 验证当前架构的 audit_architecture 常量与内核 AUDIT_ARCH_* 一致。
    ///
    /// x86_64 = 0xc000003e（AUDIT_ARCH_X86_64），
    /// aarch64 = 0xc00000b7（AUDIT_ARCH_AARCH64）。
    #[test]
    fn audit_architecture_matches_kernel_constant() {
        let arch = audit_architecture().expect("supported architecture");

        #[cfg(target_arch = "x86_64")]
        assert_eq!(arch, 0xc000_003e, "x86_64 audit architecture constant");

        #[cfg(target_arch = "aarch64")]
        assert_eq!(arch, 0xc000_00b7, "aarch64 audit architecture constant");
    }

    /// 快照：完整 no_network_filter 指令序列的长度。
    ///
    /// 基础指令 6 条（arch load + arch jeq + kill + nr load + x32 jge + kill）
    /// + 9 个网络 syscall × 2 条（jeq + ret_errno）= 18
    /// + 1 条末尾 ALLOW = 25。
    /// 任何 syscall 列表增减都会让该快照失败，强制开发者确认改动。
    #[test]
    fn no_network_filter_length_snapshot() {
        let filter = no_network_filter().expect("supported architecture");
        insta::assert_debug_snapshot!("no_network_filter_length", filter.len());
    }

    /// 快照：完整指令序列的 (code, jt, jf, k) 四元组。
    ///
    /// 捕获每条 BPF 指令的完整语义，是字节码级别的 golden file。
    #[test]
    fn no_network_filter_instructions_snapshot() {
        let filter = no_network_filter().expect("supported architecture");
        let instructions: Vec<(u16, u8, u8, u32)> =
            filter.iter().map(|f| (f.code, f.jt, f.jf, f.k)).collect();
        insta::assert_debug_snapshot!("no_network_filter_instructions", instructions);
    }

    /// 验证架构检查指令：第二条指令是 `jeq arch`，不匹配则跳到 KILL。
    #[test]
    fn architecture_check_is_second_instruction() {
        let filter = no_network_filter().expect("supported architecture");
        let arch = audit_architecture().expect("supported architecture");

        // 指令 0: BPF_LD_W_ABS  load arch field
        assert_eq!(filter[0].code, BPF_LD_W_ABS);
        assert_eq!(filter[0].k, SECCOMP_DATA_ARCH_OFFSET);

        // 指令 1: BPF_JMP_JEQ_K arch => jt=1（跳过 kill）, jf=0（落入 kill）
        assert_eq!(filter[1].code, BPF_JMP_JEQ_K);
        assert_eq!(filter[1].k, arch);
        assert_eq!(
            filter[1].jt, 1,
            "arch match should skip the KILL instruction"
        );
        assert_eq!(filter[1].jf, 0, "arch mismatch should fall through to KILL");

        // 指令 2: KILL_PROCESS
        assert_eq!(filter[2].code, BPF_RET_K);
        assert_eq!(filter[2].k, SECCOMP_RET_KILL_PROCESS);
    }

    /// 验证 X32 syscall bit 检查：JGE 指令阈值是 X32_SYSCALL_BIT。
    ///
    /// x32 ABI 的 syscall 号设置了 0x40000000 位，必须先 kill 这些以
    /// 防绕过（x32 与 native 共享同一过滤程序时编号空间不同）。
    #[test]
    fn x32_syscall_bit_is_filtered() {
        let filter = no_network_filter().expect("supported architecture");

        // 指令 3: load nr
        assert_eq!(filter[3].code, BPF_LD_W_ABS);
        assert_eq!(filter[3].k, SECCOMP_DATA_NR_OFFSET);

        // 指令 4: JGE X32_SYSCALL_BIT => jt=0（落入 kill）, jf=1（跳过 kill）
        let jge = &filter[4];
        assert_eq!(jge.code, BPF_JMP_JGE_K);
        assert_eq!(jge.k, X32_SYSCALL_BIT);
        assert_eq!(jge.jt, 0, "x32 syscall should fall through to KILL");
        assert_eq!(jge.jf, 1, "native syscall should skip the KILL");

        // 指令 5: KILL_PROCESS
        assert_eq!(filter[5].code, BPF_RET_K);
        assert_eq!(filter[5].k, SECCOMP_RET_KILL_PROCESS);
    }

    /// 验证 9 个网络 syscall 都有对应的 (jeq, ret_errno) 指令对，
    /// 且 errno 返回值是 EPERM。
    #[test]
    fn all_network_syscalls_return_eperm() {
        let filter = no_network_filter().expect("supported architecture");

        let expected_syscalls: [libc::c_long; 9] = [
            libc::SYS_socket,
            libc::SYS_socketpair,
            libc::SYS_connect,
            libc::SYS_bind,
            libc::SYS_listen,
            libc::SYS_accept,
            libc::SYS_accept4,
            libc::SYS_sendto,
            libc::SYS_recvfrom,
        ];

        // 指令 6..6+18 是 9 个 (jeq, ret_errno) 对
        let syscall_block = &filter[6..6 + expected_syscalls.len() * 2];
        for (i, &expected) in expected_syscalls.iter().enumerate() {
            let jeq = &syscall_block[i * 2];
            let ret = &syscall_block[i * 2 + 1];

            assert_eq!(
                jeq.code, BPF_JMP_JEQ_K,
                "syscall #{} should be a JEQ_K instruction",
                i
            );
            assert_eq!(jeq.k, expected as u32, "syscall #{} number mismatch", i);
            // jt=0 => match falls through to the paired RET_ERRNO
            assert_eq!(jeq.jt, 0, "syscall match should fall through to RET_ERRNO");
            // jf=1 => no-match skips the paired RET_ERRNO
            assert_eq!(jeq.jf, 1, "syscall no-match should skip RET_ERRNO");

            assert_eq!(ret.code, BPF_RET_K);
            assert_eq!(
                ret.k,
                SECCOMP_RET_ERRNO | libc::EPERM as u32,
                "syscall #{} should return EPERM",
                i
            );
        }
    }

    /// 验证末尾兜底指令是 ALLOW（非网络 syscall 放行）。
    #[test]
    fn final_instruction_allows_non_network_syscalls() {
        let filter = no_network_filter().expect("supported architecture");
        let last = filter.last().expect("filter is non-empty");
        assert_eq!(last.code, BPF_RET_K);
        assert_eq!(last.k, SECCOMP_RET_ALLOW);
    }

    /// 验证过滤程序不超过 BPF 指令上限（sock_fprog.len 是 u16）。
    #[test]
    fn filter_fits_u16_instruction_limit() {
        let filter = no_network_filter().expect("supported architecture");
        let len: u64 = filter.len() as u64;
        assert!(
            len <= u16::MAX as u64,
            "filter length {len} exceeds u16 limit"
        );
    }

    /// 验证 install_no_network_filter 的程序装配逻辑：filter 长度等于
    /// sock_fprog.len，且指针非空。不实际安装（仅构造程序结构）。
    #[test]
    fn filter_assembles_into_sock_fprog() {
        let filter = no_network_filter().expect("supported architecture");
        let len_u16: u16 = filter
            .len()
            .try_into()
            .expect("filter fits u16 (validated above)");
        // 模拟 install_no_network_filter 的程序装配，但不调用 prctl
        let _program = libc::sock_fprog {
            len: len_u16,
            filter: filter.as_ptr() as *mut libc::sock_filter,
        };
        // 若能编译并运行到此处，说明装配逻辑正确。
    }
}
