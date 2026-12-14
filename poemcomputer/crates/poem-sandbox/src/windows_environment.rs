/// Windows 沙箱子进程允许从父进程继承的环境变量名（大小写不敏感）。
pub const SANDBOX_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "PATHEXT",
    "SystemRoot",
    "windir",
    "SystemDrive",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "COMSPEC",
    "LANG",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "OS",
];

/// 名称中包含这些片段（大小写不敏感）的父进程变量即使在白名单中也不继承。
const SANDBOX_ENV_SENSITIVE_MARKERS: &[&str] =
    &["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "ACCESS"];

/// 为沙箱子进程构造环境变量列表。
///
/// - `parent` 中只有白名单内且不含敏感片段的变量会被保留；其余全部丢弃。
/// - `explicit` 是沙箱请求/配置显式设置的变量，原样保留（包括名称含敏感片段的变量），
///   并覆盖同名（大小写不敏感）的父进程变量。
pub fn filter_sandbox_environment(
    parent: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
    explicit: &[(std::ffi::OsString, std::ffi::OsString)],
) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    fn upsert(
        entries: &mut Vec<(std::ffi::OsString, std::ffi::OsString)>,
        name: std::ffi::OsString,
        value: std::ffi::OsString,
    ) {
        let key = name.to_string_lossy().into_owned();
        entries.retain(|(existing, _)| !existing.to_string_lossy().eq_ignore_ascii_case(&key));
        entries.push((name, value));
    }

    let mut result = Vec::new();
    for (name, value) in parent {
        let name_text = name.to_string_lossy().into_owned();
        if is_sandbox_env_allowed(&name_text) {
            upsert(&mut result, name, value);
        }
    }
    for (name, value) in explicit {
        upsert(&mut result, name.clone(), value.clone());
    }
    result
}

fn is_sandbox_env_allowed(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    SANDBOX_ENV_ALLOWLIST
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(name))
        && !SANDBOX_ENV_SENSITIVE_MARKERS
            .iter()
            .any(|marker| upper.contains(&marker.to_ascii_uppercase()))
}

#[cfg(windows)]
pub fn build_windows_environment_block(
    entries: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Result<Vec<u16>, String> {
    use std::os::windows::ffi::OsStrExt;

    let encoded = entries
        .into_iter()
        .filter_map(|(key, value)| {
            let key = key.encode_wide().collect::<Vec<_>>();
            let value = value.encode_wide().collect::<Vec<_>>();
            if key.is_empty() || key.contains(&0) || value.contains(&0) {
                return None; // 跳过空 key 或包含 NUL 的条目
            }
            if key.first() == Some(&(b'=' as u16)) {
                // Windows 特殊条目：=X: 表示驱动器当前目录（如 =C:=C:\work）。
                // 也兼容其他 = 开头的特殊 key（如某些中文路径环境中的变体），
                // 只要不是标准的 =X: 格式就跳过，不作为错误处理。
                let is_drive_current_dir = key.len() == 3
                    && ((b'A' as u16..=b'Z' as u16).contains(&key[1])
                        || (b'a' as u16..=b'z' as u16).contains(&key[1]))
                    && key[2] == b':' as u16;
                if !is_drive_current_dir {
                    // 跳过无法识别的 = 开头特殊 key，而不是报错。
                    // 这兼容中文目录路径或非标准 Windows 环境变量。
                    return None;
                }
            } else if key.contains(&(b'=' as u16)) {
                return None; // 跳过普通 key 中包含 '=' 的非法条目
            }
            Some((key, value))
        })
        .collect::<Vec<_>>();

    // CreateProcessW 将环境块视为一组不区分大小写的名称。
    // HashMap/vars_os 可能包含不同大小写的重复项（PATH/path），
    // 保留两者会使子环境在 Windows 上不确定。保留最后一个值，
    // 匹配启动器使用的覆盖语义。
    let mut deduplicated = Vec::with_capacity(encoded.len());
    for entry in encoded {
        deduplicated.retain(|existing: &(Vec<u16>, Vec<u16>)| {
            !windows_environment_key_eq_units(&existing.0, &entry.0)
        });
        deduplicated.push(entry);
    }
    let mut encoded = deduplicated;
    encoded.sort_by(|left, right| compare_windows_env_keys(&left.0, &right.0));

    let mut block = Vec::new();
    for (key, value) in encoded {
        block.extend(key);
        block.push(b'=' as u16);
        block.extend(value);
        block.push(0);
    }
    // 有效的 Windows 环境块以两个连续的 NUL 终止，
    // 包括空环境情况（没有条目终止符）。
    if block.is_empty() {
        block.extend([0, 0]);
    } else {
        block.push(0);
    }
    if block.len() > 32_767 {
        return Err("Windows environment block exceeds the 32767 UTF-16 unit limit".to_string());
    }
    Ok(block)
}

#[cfg(windows)]
fn windows_environment_key_eq_units(left: &[u16], right: &[u16]) -> bool {
    fn fold(unit: &u16) -> u16 {
        if (b'a' as u16..=b'z' as u16).contains(unit) {
            *unit - (b'a' as u16 - b'A' as u16)
        } else {
            *unit
        }
    }
    left.iter().map(fold).eq(right.iter().map(fold))
}

/// 关键系统环境变量的硬编码 Windows 回退值。
///
/// 当 `std::env::var_os()` 无法提供值时使用——可能因为变量被沙箱策略过滤删除，
/// 或者因为父进程环境损坏/不可访问。没有这些，Windows shell
/// (PowerShell, CMD) 会以 `ERROR_ENVVAR_NOT_FOUND` (0x800700CB) 失败启动。
const WINDOWS_ENV_FALLBACKS: &[(&str, &str)] = &[
    ("SystemRoot", r"C:\WINDOWS"),
    ("WINDIR", r"C:\WINDOWS"),
    ("ComSpec", r"C:\WINDOWS\system32\cmd.exe"),
    ("PATHEXT", ".COM;.EXE;.BAT;.CMD"),
    ("PATH", r"C:\WINDOWS\system32;C:\WINDOWS"),
    ("TEMP", r"C:\WINDOWS\Temp"),
    ("TMP", r"C:\WINDOWS\Temp"),
];

/// 添加系统 shell 所需的少量 Windows 变量。
///
/// 沙箱策略故意过滤用户环境变量以避免泄漏机密。仅包含 PATH 的显式环境
/// 对大多数二进制文件有效，但对 PowerShell/CMD 启动无效：这些程序在
/// 初始化期间解析 SystemRoot、ComSpec 和 PATHEXT。这些值是操作性 OS
/// 元数据，不是凭据，因此可以安全恢复。
///
/// 当父进程环境未提供所需变量时（例如 `std::env::var_os` 返回 `None`），
/// 使用硬编码的 Windows 默认值作为最后手段。每次替换都打印到 stderr，
/// 以便操作员诊断环境问题。
///
/// 返回从回退默认值补充的变量名。
/// 已提供的值（包括空值）保持不变，避免重新继承调用方明确清空的 PATH 等变量。
#[cfg(windows)]
pub fn ensure_windows_shell_environment(
    entries: &mut Vec<(std::ffi::OsString, std::ffi::OsString)>,
) -> Vec<&'static str> {
    let mut used_fallbacks: Vec<&'static str> = Vec::new();
    let mut fallback_map: std::collections::HashMap<&'static str, &'static str> =
        WINDOWS_ENV_FALLBACKS.iter().copied().collect();

    const REQUIRED: &[&str] = &[
        "SystemRoot",
        "WINDIR",
        "ComSpec",
        "PATHEXT",
        "PATH",
        "TEMP",
        "TMP",
    ];
    for &name in REQUIRED {
        if entries
            .iter()
            .any(|(key, _)| key.to_string_lossy().eq_ignore_ascii_case(name))
        {
            continue;
        }
        // 变量完全缺失 — 尝试父环境，然后回退。
        if let Some(value) = std::env::var_os(name).filter(|value| !value.is_empty()) {
            entries.push((std::ffi::OsString::from(name), value));
        } else if let Some(fallback) = fallback_map.remove(name) {
            entries.push((
                std::ffi::OsString::from(name),
                std::ffi::OsString::from(fallback),
            ));
            used_fallbacks.push(name);
            eprintln!(
                "[poem-sandbox] WARNING: environment variable \"{name}\" was missing from both the \
                 sandbox policy and the parent process; using hardcoded fallback: \"{fallback}\". \
                 Root cause: SandboxPolicy.allowed_env likely filters this variable and \
                 std::env::var_os(\"{name}\") returned None."
            );
        }
    }
    used_fallbacks
}

/// 读取进程环境而不丢失 Windows 隐藏的驱动器当前目录条目
/// （例如 `=C:=C:\\work`）。`std::env::vars_os()` 仅暴露常规的
/// `NAME=value` 对，因此在重建 CreateProcess 环境块时不能使用。
#[cfg(windows)]
pub fn inherited_windows_environment()
-> Result<Vec<(std::ffi::OsString, std::ffi::OsString)>, String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::Environment::{FreeEnvironmentStringsW, GetEnvironmentStringsW};
    use windows::core::PCWSTR;

    let raw = unsafe { GetEnvironmentStringsW() };
    if raw.is_null() {
        return Err("GetEnvironmentStringsW returned a null block".to_string());
    }

    let parsed = (|| {
        let mut entries = Vec::new();
        let mut offset = 0usize;
        loop {
            let mut end = offset;
            while unsafe { *raw.0.add(end) } != 0 {
                end += 1;
                if end - offset > 32_767 {
                    return Err("Windows inherited environment entry is unterminated".to_string());
                }
            }
            if end == offset {
                break;
            }
            let entry = unsafe { std::slice::from_raw_parts(raw.0.add(offset), end - offset) };
            let separator = if entry.first() == Some(&(b'=' as u16)) {
                entry
                    .iter()
                    .skip(1)
                    .position(|unit| *unit == b'=' as u16)
                    .map(|position| position + 1)
            } else {
                entry.iter().position(|unit| *unit == b'=' as u16)
            }
            .ok_or_else(|| "Windows inherited environment entry has no separator".to_string())?;
            let key = OsString::from_wide(&entry[..separator]);
            let value = OsString::from_wide(&entry[separator + 1..]);
            entries.push((key, value));
            offset = end + 1;
        }
        Ok(entries)
    })();

    let _ = unsafe { FreeEnvironmentStringsW(PCWSTR(raw.0 as *const u16)) };
    parsed
}

#[cfg(windows)]
fn compare_windows_env_keys(left: &[u16], right: &[u16]) -> std::cmp::Ordering {
    let left = String::from_utf16_lossy(left).to_uppercase();
    let right = String::from_utf16_lossy(right).to_uppercase();
    left.encode_utf16().cmp(right.encode_utf16())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStringExt;

    #[test]
    fn environment_block_is_sorted_terminated_and_wtf16_safe() {
        let block = build_windows_environment_block([
            ("z_key".into(), "last".into()),
            ("A_KEY".into(), std::ffi::OsString::from_wide(&[0xD800])),
        ])
        .unwrap();
        assert_eq!(block.last(), Some(&0));
        assert_eq!(block[block.len() - 2], 0);
        assert!(block.contains(&0xD800));
        let a_position = block.iter().position(|unit| *unit == b'A' as u16).unwrap();
        let z_position = block.iter().position(|unit| *unit == b'z' as u16).unwrap();
        assert!(a_position < z_position);
    }

    #[test]
    fn environment_block_skips_embedded_nul_entries() {
        // 包含 NUL 的条目应该被跳过而不是报错
        let bad = std::ffi::OsString::from_wide(&[b'x' as u16, 0, b'y' as u16]);
        let block = build_windows_environment_block([("KEY".into(), bad.clone())]).unwrap();
        assert_eq!(block, vec![0, 0]); // 空环境块（坏条目被跳过）
        // 正常条目不受影响
        let block =
            build_windows_environment_block([("BAD".into(), bad), ("GOOD".into(), "value".into())])
                .unwrap();
        let text = String::from_utf16_lossy(&block);
        assert!(text.contains("GOOD=value"));
        assert!(!text.contains("BAD"));
    }

    #[test]
    fn empty_environment_block_has_double_nul_terminator() {
        let block = build_windows_environment_block(std::iter::empty()).unwrap();
        assert_eq!(block, vec![0, 0]);
    }

    #[test]
    fn environment_block_skips_invalid_special_key() {
        // 无效的 = 开头特殊 key 应该被跳过而不是报错
        let block = build_windows_environment_block([("=BAD".into(), "value".into())]).unwrap();
        assert_eq!(block, vec![0, 0]); // 空环境块（=BAD 被跳过）
        assert!(build_windows_environment_block([("=C:".into(), "C:\\work".into())]).is_ok());
    }

    #[test]
    fn environment_block_handles_chinese_paths() {
        // 中文目录路径的环境变量应该正常工作
        let block = build_windows_environment_block([
            (
                "USERPROFILE".into(),
                std::ffi::OsString::from("C:\\Users\\用户"),
            ),
            (
                "TEMP".into(),
                std::ffi::OsString::from("C:\\Users\\用户\\AppData\\Local\\Temp"),
            ),
        ]);
        assert!(block.is_ok());
        let block = block.unwrap();
        let text = String::from_utf16_lossy(&block);
        assert!(text.contains("USERPROFILE=C:\\Users\\用户"));
        assert!(text.contains("TEMP=C:\\Users\\用户\\AppData\\Local\\Temp"));
    }

    #[test]
    fn explicit_shell_environment_restores_required_windows_variables() {
        let mut entries = vec![("PATH".into(), "C:\\Windows\\System32".into())];
        let _fallbacks = ensure_windows_shell_environment(&mut entries);
        for name in ["SystemRoot", "WINDIR", "ComSpec", "PATHEXT"] {
            assert!(
                entries
                    .iter()
                    .any(|(key, _)| key.to_string_lossy().eq_ignore_ascii_case(name))
            );
        }
    }

    #[test]
    fn explicit_shell_environment_preserves_empty_required_values() {
        let mut entries = WINDOWS_ENV_FALLBACKS
            .iter()
            .map(|(key, _)| (key.to_ascii_lowercase().into(), "".into()))
            .collect::<Vec<_>>();
        let expected = entries.clone();
        let fallbacks = ensure_windows_shell_environment(&mut entries);
        assert_eq!(entries, expected);
        assert!(fallbacks.is_empty());
    }

    #[test]
    fn environment_block_deduplicates_case_insensitive_names() {
        let block = build_windows_environment_block([
            ("PATH".into(), "first".into()),
            ("path".into(), "last".into()),
        ])
        .unwrap();
        let entries = block
            .split(|unit| *unit == 0)
            .filter(|entry| !entry.is_empty())
            .map(String::from_utf16_lossy)
            .collect::<Vec<_>>();
        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry.starts_with("path=") || entry.starts_with("PATH="))
                .count(),
            1
        );
        assert!(entries.iter().any(|entry| entry.ends_with("=last")));
    }

    #[test]
    fn inherited_environment_can_be_rebuilt() {
        let entries = inherited_windows_environment().unwrap();
        let block = build_windows_environment_block(entries).unwrap();
        assert_eq!(block.last(), Some(&0));
        assert_eq!(block.get(block.len().saturating_sub(2)), Some(&0));
    }
}

#[cfg(test)]
mod sandbox_env_filter_tests {
    use super::*;
    use std::ffi::OsString;

    fn pair(key: &str, value: &str) -> (OsString, OsString) {
        (OsString::from(key), OsString::from(value))
    }

    fn names(entries: &[(OsString, OsString)]) -> Vec<String> {
        let mut names: Vec<String> = entries
            .iter()
            .map(|(key, _)| key.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn keeps_allowlisted_variables_and_drops_everything_else() {
        let parent = vec![
            pair("PATH", r"C:\Windows\system32"),
            pair("SystemRoot", r"C:\Windows"),
            pair("ProgramFiles(x86)", r"C:\Program Files (x86)"),
            pair("USERPROFILE", r"C:\Users\me"),
            pair("MY_APP_SETTING", "value"),
            pair("HTTP_PROXY", "http://proxy"),
        ];
        let filtered = filter_sandbox_environment(parent, &[]);
        assert_eq!(
            names(&filtered),
            vec!["PATH", "ProgramFiles(x86)", "SystemRoot", "USERPROFILE"]
        );
    }

    #[test]
    fn allowlist_match_is_case_insensitive() {
        let parent = vec![pair("path", r"C:\bin"), pair("comspec", "cmd.exe")];
        let filtered = filter_sandbox_environment(parent, &[]);
        assert_eq!(names(&filtered), vec!["comspec", "path"]);
    }

    #[test]
    fn sensitive_names_are_dropped_from_parent() {
        let parent = vec![
            pair("GITHUB_TOKEN", "t"),
            pair("AWS_SECRET_ACCESS_KEY", "s"),
            pair("DB_PASSWORD", "p"),
            pair("PASSWD", "p"),
            pair("api_key", "k"),
            pair("ACCESS_TOKEN", "a"),
            pair("TEMP", r"C:\Temp"),
        ];
        let filtered = filter_sandbox_environment(parent, &[]);
        assert_eq!(names(&filtered), vec!["TEMP"]);
    }

    #[test]
    fn explicit_config_values_are_kept_and_override_parent() {
        let parent = vec![pair("PATH", r"C:\parent")];
        let explicit = vec![
            pair("path", r"C:\explicit"),
            pair("GITHUB_TOKEN", "requested"),
        ];
        let filtered = filter_sandbox_environment(parent, &explicit);
        assert_eq!(names(&filtered), vec!["GITHUB_TOKEN", "path"]);
        let path = filtered
            .iter()
            .find(|(key, _)| key.to_string_lossy().eq_ignore_ascii_case("PATH"))
            .unwrap();
        assert_eq!(path.1, OsString::from(r"C:\explicit"));
    }
}
