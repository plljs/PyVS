//! Windows Filtering Platform (WFP) 内核网络过滤。
//!
//! 提供两种 scope 的 WFP 过滤器：
//! - **持久过滤器（优先）**：按用户账户 SID scope，创建持久对象，
//!   阻断 DNS 53/853、SMB 445/139、ICMP 等危险端口。
//! - **临时过滤器（降级）**：非持久，进程退出时自动清理。
//!
//! WFP 是 Windows 内核网络过滤框架，比 AppContainer 能力令牌更底层。
//! 参考：Codex `windows-sandbox-rs/src/wfp.rs`。
//!
//! 通过 `wfp` feature 启用（需管理员权限运行）。

#![cfg(feature = "wfp")]
#![cfg(target_os = "windows")]
// 此模块是显式的管理/实验性 WFP 能力。默认沙箱后端故意保持失败关闭，
// 直到实现经过验证的进程范围 ALE 条件；保持其公共管理 API 可用，
// 而不在生产模块中隐藏警告。
#![allow(dead_code)]

use crate::common::NetworkAccessLevel;
use poem_i18n::{t, t_with_params};
use std::ffi::OsStr;
use std::mem::zeroed;
use std::os::windows::ffi::OsStrExt;
use std::ptr::null_mut;
use tracing::{debug, warn};
use windows_sys::Win32::Foundation::{
    FWP_E_ALREADY_EXISTS, FWP_E_FILTER_NOT_FOUND, FWP_E_NOT_FOUND, HANDLE, HLOCAL, LocalFree,
};
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::{
    FWP_ACTION_BLOCK, FWP_BYTE_BLOB, FWP_CONDITION_VALUE0, FWP_CONDITION_VALUE0_0, FWP_EMPTY,
    FWP_MATCH_EQUAL, FWP_SECURITY_DESCRIPTOR_TYPE, FWP_UINT8, FWP_UINT16, FWP_VALUE0, FWPM_ACTION0,
    FWPM_ACTION0_0, FWPM_CONDITION_ALE_USER_ID, FWPM_CONDITION_IP_PROTOCOL,
    FWPM_CONDITION_IP_REMOTE_PORT, FWPM_DISPLAY_DATA0, FWPM_FILTER_CONDITION0,
    FWPM_FILTER_FLAG_PERSISTENT, FWPM_FILTER0, FWPM_FILTER0_0, FWPM_LAYER_ALE_AUTH_CONNECT_V4,
    FWPM_LAYER_ALE_AUTH_CONNECT_V6, FWPM_LAYER_ALE_RESOURCE_ASSIGNMENT_V4,
    FWPM_LAYER_ALE_RESOURCE_ASSIGNMENT_V6, FWPM_PROVIDER_FLAG_PERSISTENT, FWPM_PROVIDER0,
    FWPM_SESSION0, FWPM_SUBLAYER_FLAG_PERSISTENT, FWPM_SUBLAYER0, FwpmEngineClose0,
    FwpmEngineOpen0, FwpmFilterAdd0, FwpmFilterDeleteByKey0, FwpmProviderAdd0, FwpmSubLayerAdd0,
    FwpmTransactionAbort0, FwpmTransactionBegin0, FwpmTransactionCommit0,
};
use windows_sys::Win32::Networking::WinSock::{IPPROTO_ICMP, IPPROTO_ICMPV6};
use windows_sys::Win32::Security::Authorization::{
    BuildExplicitAccessWithNameW, BuildSecurityDescriptorW, EXPLICIT_ACCESS_W,
};
use windows_sys::Win32::Security::PSECURITY_DESCRIPTOR;
use windows_sys::Win32::System::Rpc::RPC_C_AUTHN_DEFAULT;
use windows_sys::core::GUID;

// GRANT_ACCESS 常量值（Win32::Security::Authorization::GRANT_ACCESS = 0x00000001）
const GRANT_ACCESS: u32 = 0x00000001;

// ─────────────────────────────────────────────────────────────────────────────
// 稳定 GUID（PoemAI 拥有身份，不重新生成以避免孤儿对象）
// ─────────────────────────────────────────────────────────────────────────────

const PROVIDER_KEY: GUID = GUID::from_u128(0x3a1b2c3d_4e5f_6a7b_8c9d_0e1f2a3b4c5d);
const SUBLAYER_KEY: GUID = GUID::from_u128(0x4b5c6d7e_8f9a_0b1c_2d3e_4f5a6b7c8d9e);

// ─────────────────────────────────────────────────────────────────────────────
// Filter Specs：12 个阻断规则
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
enum ConditionSpec {
    User,
    Protocol(u8),
    RemotePort(u16),
}

#[derive(Clone, Copy)]
struct FilterSpec {
    key: GUID,
    name: &'static str,
    description: &'static str,
    layer_key: GUID,
    conditions: &'static [ConditionSpec],
}

const FILTER_SPECS: &[FilterSpec] = &[
    FilterSpec {
        key: GUID::from_u128(0x1a2b3c4d_5e6f_7a8b_9c0d_1e2f3a4b5c6d),
        name: "poem_wfp_icmp_connect_v4",
        description: "Block PoemAI sandbox ICMP connect v4",
        layer_key: FWPM_LAYER_ALE_AUTH_CONNECT_V4,
        conditions: &[
            ConditionSpec::User,
            ConditionSpec::Protocol(IPPROTO_ICMP as u8),
        ],
    },
    FilterSpec {
        key: GUID::from_u128(0x2b3c4d5e_6f7a_8b9c_0d1e_2f3a4b5c6d7e),
        name: "poem_wfp_icmp_connect_v6",
        description: "Block PoemAI sandbox ICMP connect v6",
        layer_key: FWPM_LAYER_ALE_AUTH_CONNECT_V6,
        conditions: &[
            ConditionSpec::User,
            ConditionSpec::Protocol(IPPROTO_ICMPV6 as u8),
        ],
    },
    FilterSpec {
        key: GUID::from_u128(0x3c4d5e6f_7a8b_9c0d_1e2f_3a4b5c6d7e8f),
        name: "poem_wfp_icmp_assign_v4",
        description: "Block PoemAI sandbox ICMP resource assignment v4",
        layer_key: FWPM_LAYER_ALE_RESOURCE_ASSIGNMENT_V4,
        conditions: &[
            ConditionSpec::User,
            ConditionSpec::Protocol(IPPROTO_ICMP as u8),
        ],
    },
    FilterSpec {
        key: GUID::from_u128(0x4d5e6f7a_8b9c_0d1e_2f3a_4b5c6d7e8f9a),
        name: "poem_wfp_icmp_assign_v6",
        description: "Block PoemAI sandbox ICMP resource assignment v6",
        layer_key: FWPM_LAYER_ALE_RESOURCE_ASSIGNMENT_V6,
        conditions: &[
            ConditionSpec::User,
            ConditionSpec::Protocol(IPPROTO_ICMPV6 as u8),
        ],
    },
    FilterSpec {
        key: GUID::from_u128(0x5e6f7a8b_9c0d_1e2f_3a4b_5c6d7e8f9a0b),
        name: "poem_wfp_dns_53_v4",
        description: "Block PoemAI sandbox DNS port 53 v4",
        layer_key: FWPM_LAYER_ALE_AUTH_CONNECT_V4,
        conditions: &[ConditionSpec::User, ConditionSpec::RemotePort(53)],
    },
    FilterSpec {
        key: GUID::from_u128(0x6f7a8b9c_0d1e_2f3a_4b5c_6d7e8f9a0b1c),
        name: "poem_wfp_dns_53_v6",
        description: "Block PoemAI sandbox DNS port 53 v6",
        layer_key: FWPM_LAYER_ALE_AUTH_CONNECT_V6,
        conditions: &[ConditionSpec::User, ConditionSpec::RemotePort(53)],
    },
    FilterSpec {
        key: GUID::from_u128(0x7a8b9c0d_1e2f_3a4b_5c6d_7e8f9a0b1c2d),
        name: "poem_wfp_dns_853_v4",
        description: "Block PoemAI sandbox DNS-over-TLS port 853 v4",
        layer_key: FWPM_LAYER_ALE_AUTH_CONNECT_V4,
        conditions: &[ConditionSpec::User, ConditionSpec::RemotePort(853)],
    },
    FilterSpec {
        key: GUID::from_u128(0x8b9c0d1e_2f3a_4b5c_6d7e_8f9a0b1c2d3e),
        name: "poem_wfp_dns_853_v6",
        description: "Block PoemAI sandbox DNS-over-TLS port 853 v6",
        layer_key: FWPM_LAYER_ALE_AUTH_CONNECT_V6,
        conditions: &[ConditionSpec::User, ConditionSpec::RemotePort(853)],
    },
    FilterSpec {
        key: GUID::from_u128(0x9c0d1e2f_3a4b_5c6d_7e8f_9a0b1c2d3e4f),
        name: "poem_wfp_smb_445_v4",
        description: "Block PoemAI sandbox SMB port 445 v4",
        layer_key: FWPM_LAYER_ALE_AUTH_CONNECT_V4,
        conditions: &[ConditionSpec::User, ConditionSpec::RemotePort(445)],
    },
    FilterSpec {
        key: GUID::from_u128(0x0d1e2f3a_4b5c_6d7e_8f9a_0b1c2d3e4f5a),
        name: "poem_wfp_smb_445_v6",
        description: "Block PoemAI sandbox SMB port 445 v6",
        layer_key: FWPM_LAYER_ALE_AUTH_CONNECT_V6,
        conditions: &[ConditionSpec::User, ConditionSpec::RemotePort(445)],
    },
    FilterSpec {
        key: GUID::from_u128(0x1e2f3a4b_5c6d_7e8f_9a0b_1c2d3e4f5a6b),
        name: "poem_wfp_smb_139_v4",
        description: "Block PoemAI sandbox SMB port 139 v4",
        layer_key: FWPM_LAYER_ALE_AUTH_CONNECT_V4,
        conditions: &[ConditionSpec::User, ConditionSpec::RemotePort(139)],
    },
    FilterSpec {
        key: GUID::from_u128(0x2f3a4b5c_6d7e_8f9a_0b1c_2d3e4f5a6b7c),
        name: "poem_wfp_smb_139_v6",
        description: "Block PoemAI sandbox SMB port 139 v6",
        layer_key: FWPM_LAYER_ALE_AUTH_CONNECT_V6,
        conditions: &[ConditionSpec::User, ConditionSpec::RemotePort(139)],
    },
];

// ─────────────────────────────────────────────────────────────────────────────
// RAII 包装：Engine / Transaction
// ─────────────────────────────────────────────────────────────────────────────

/// WFP 引擎句柄的 RAII 包装。
struct Engine {
    handle: HANDLE,
}

impl Engine {
    fn open() -> Result<Self, String> {
        let session_name = to_wide(OsStr::new("PoemAI WFP Session"));
        let mut session: FWPM_SESSION0 = unsafe { zeroed() };
        session.displayData = FWPM_DISPLAY_DATA0 {
            name: session_name.as_ptr() as *mut _,
            description: null_mut(),
        };

        let mut handle: HANDLE = unsafe { zeroed() };
        let result = unsafe {
            FwpmEngineOpen0(
                null_mut(),
                RPC_C_AUTHN_DEFAULT as u32,
                null_mut(),
                &session,
                &mut handle,
            )
        };
        ensure_success(result, "FwpmEngineOpen0")?;
        Ok(Self { handle })
    }

    fn begin_transaction(&self) -> Result<Transaction<'_>, String> {
        let result = unsafe { FwpmTransactionBegin0(self.handle, 0) };
        ensure_success(result, "FwpmTransactionBegin0")?;
        Ok(Transaction {
            engine: self,
            committed: false,
        })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        unsafe {
            FwpmEngineClose0(self.handle);
        }
    }
}

/// WFP 事务的 RAII 包装，未提交则自动回滚。
struct Transaction<'a> {
    engine: &'a Engine,
    committed: bool,
}

impl Transaction<'_> {
    fn commit(&mut self) -> Result<(), String> {
        let result = unsafe { FwpmTransactionCommit0(self.engine.handle) };
        ensure_success(result, "FwpmTransactionCommit0")?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if !self.committed {
            unsafe {
                FwpmTransactionAbort0(self.engine.handle);
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 用户账户 SID 条件构建
// ─────────────────────────────────────────────────────────────────────────────

/// 用户账户 SID 匹配条件（用于 FWPM_CONDITION_ALE_USER_ID）。
struct UserMatchCondition {
    security_descriptor: PSECURITY_DESCRIPTOR,
    blob: FWP_BYTE_BLOB,
}

impl UserMatchCondition {
    fn for_account(account: &str) -> Result<Self, String> {
        let account_w = to_wide(OsStr::new(account));
        let mut access: EXPLICIT_ACCESS_W = unsafe { zeroed() };
        unsafe {
            BuildExplicitAccessWithNameW(
                &mut access,
                account_w.as_ptr(),
                0x00000002, // FWP_ACTRL_MATCH_FILTER
                0x00000001, // GRANT_ACCESS
                0,
            );
        }

        let mut security_descriptor: PSECURITY_DESCRIPTOR = null_mut();
        let mut security_descriptor_len = 0;
        let result = unsafe {
            BuildSecurityDescriptorW(
                null_mut(),
                null_mut(),
                1,
                &access,
                0,
                null_mut(),
                null_mut(),
                &mut security_descriptor_len,
                &mut security_descriptor,
            )
        };
        ensure_success(result, "BuildSecurityDescriptorW")?;

        Ok(Self {
            security_descriptor,
            blob: FWP_BYTE_BLOB {
                size: security_descriptor_len,
                data: security_descriptor as *mut u8,
            },
        })
    }
}

impl Drop for UserMatchCondition {
    fn drop(&mut self) {
        if !self.security_descriptor.is_null() {
            unsafe {
                LocalFree(self.security_descriptor as HLOCAL);
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Provider / SubLayer / Filter 创建
// ─────────────────────────────────────────────────────────────────────────────

fn ensure_provider(engine: HANDLE) -> Result<(), String> {
    let provider_name = to_wide(OsStr::new("PoemAI WFP Provider"));
    let provider_description = to_wide(OsStr::new("Persistent WFP provider for PoemAI sandbox"));
    let provider = FWPM_PROVIDER0 {
        providerKey: PROVIDER_KEY,
        displayData: FWPM_DISPLAY_DATA0 {
            name: provider_name.as_ptr() as *mut _,
            description: provider_description.as_ptr() as *mut _,
        },
        flags: FWPM_PROVIDER_FLAG_PERSISTENT,
        providerData: empty_blob(),
        serviceName: null_mut(),
    };

    let result = unsafe { FwpmProviderAdd0(engine, &provider, null_mut()) };
    ensure_success_or(result, "FwpmProviderAdd0", &[FWP_E_ALREADY_EXISTS as u32])
}

fn ensure_sublayer(engine: HANDLE) -> Result<(), String> {
    let sublayer_name = to_wide(OsStr::new("PoemAI WFP SubLayer"));
    let sublayer_description = to_wide(OsStr::new("Persistent WFP sublayer for PoemAI sandbox"));
    let provider_key = PROVIDER_KEY;
    let sublayer = FWPM_SUBLAYER0 {
        subLayerKey: SUBLAYER_KEY,
        displayData: FWPM_DISPLAY_DATA0 {
            name: sublayer_name.as_ptr() as *mut _,
            description: sublayer_description.as_ptr() as *mut _,
        },
        flags: FWPM_SUBLAYER_FLAG_PERSISTENT,
        providerKey: &provider_key as *const _ as *mut _,
        providerData: empty_blob(),
        weight: 0x8000,
    };

    let result = unsafe { FwpmSubLayerAdd0(engine, &sublayer, null_mut()) };
    ensure_success_or(result, "FwpmSubLayerAdd0", &[FWP_E_ALREADY_EXISTS as u32])
}

fn add_filter(
    engine: HANDLE,
    spec: &FilterSpec,
    user_condition: &UserMatchCondition,
    persistent: bool,
) -> Result<(), String> {
    let filter_name = to_wide(OsStr::new(spec.name));
    let filter_description = to_wide(OsStr::new(spec.description));
    let mut filter_conditions = build_conditions(spec.conditions, user_condition);
    let provider_key = PROVIDER_KEY;
    let filter = FWPM_FILTER0 {
        filterKey: spec.key,
        displayData: FWPM_DISPLAY_DATA0 {
            name: filter_name.as_ptr() as *mut _,
            description: filter_description.as_ptr() as *mut _,
        },
        flags: if persistent {
            FWPM_FILTER_FLAG_PERSISTENT
        } else {
            0
        },
        providerKey: &provider_key as *const _ as *mut _,
        providerData: empty_blob(),
        layerKey: spec.layer_key,
        subLayerKey: SUBLAYER_KEY,
        weight: empty_value(),
        numFilterConditions: filter_conditions.len() as u32,
        filterCondition: filter_conditions.as_mut_ptr(),
        action: FWPM_ACTION0 {
            r#type: FWP_ACTION_BLOCK,
            Anonymous: FWPM_ACTION0_0 {
                filterType: zero_guid(),
            },
        },
        Anonymous: FWPM_FILTER0_0 { rawContext: 0 },
        reserved: null_mut(),
        filterId: 0,
        effectiveWeight: empty_value(),
    };

    let mut filter_id = 0_u64;
    let result = unsafe { FwpmFilterAdd0(engine, &filter, null_mut(), &mut filter_id) };
    ensure_success(result, &format!("FwpmFilterAdd0({})", spec.name))
}

fn build_conditions(
    specs: &[ConditionSpec],
    user_condition: &UserMatchCondition,
) -> Vec<FWPM_FILTER_CONDITION0> {
    specs
        .iter()
        .map(|spec| match spec {
            ConditionSpec::User => FWPM_FILTER_CONDITION0 {
                fieldKey: FWPM_CONDITION_ALE_USER_ID,
                matchType: FWP_MATCH_EQUAL,
                conditionValue: FWP_CONDITION_VALUE0 {
                    r#type: FWP_SECURITY_DESCRIPTOR_TYPE,
                    Anonymous: FWP_CONDITION_VALUE0_0 {
                        sd: &user_condition.blob as *const _ as *mut _,
                    },
                },
            },
            ConditionSpec::Protocol(protocol) => FWPM_FILTER_CONDITION0 {
                fieldKey: FWPM_CONDITION_IP_PROTOCOL,
                matchType: FWP_MATCH_EQUAL,
                conditionValue: FWP_CONDITION_VALUE0 {
                    r#type: FWP_UINT8,
                    Anonymous: FWP_CONDITION_VALUE0_0 { uint8: *protocol },
                },
            },
            ConditionSpec::RemotePort(port) => FWPM_FILTER_CONDITION0 {
                fieldKey: FWPM_CONDITION_IP_REMOTE_PORT,
                matchType: FWP_MATCH_EQUAL,
                conditionValue: FWP_CONDITION_VALUE0 {
                    r#type: FWP_UINT16,
                    Anonymous: FWP_CONDITION_VALUE0_0 { uint16: *port },
                },
            },
        })
        .collect()
}

fn delete_filter_if_present(engine: HANDLE, key: &GUID) -> Result<(), String> {
    let result = unsafe { FwpmFilterDeleteByKey0(engine, key) };
    ensure_success_or(
        result,
        "FwpmFilterDeleteByKey0",
        &[FWP_E_FILTER_NOT_FOUND as u32, FWP_E_NOT_FOUND as u32],
    )
}

// ─────────────────────────────────────────────────────────────────────────────
// 公开 API
// ─────────────────────────────────────────────────────────────────────────────

/// WFP 是否可用（需要管理员权限）。
pub fn is_wfp_available() -> bool {
    Engine::open().is_ok()
}

/// 为指定用户账户安装持久 WFP 过滤器。
///
/// 需要管理员权限。返回安装的过滤器数量。
pub fn install_wfp_filters_for_account(account: &str) -> Result<usize, String> {
    let engine = Engine::open()?;
    let mut transaction = engine.begin_transaction()?;
    ensure_provider(engine.handle)?;
    ensure_sublayer(engine.handle)?;

    let user_condition = UserMatchCondition::for_account(account)?;
    let mut installed_count = 0;
    for spec in FILTER_SPECS {
        delete_filter_if_present(engine.handle, &spec.key)?;
        add_filter(engine.handle, spec, &user_condition, true)?;
        installed_count += 1;
    }

    transaction.commit()?;
    debug!(
        "{}",
        t_with_params(
            "sandbox.wfpPersistentFiltersInstalled",
            &[("count", &installed_count.to_string())]
        )
    );
    Ok(installed_count)
}

/// 为指定进程 PID 安装临时 WFP 过滤器（非持久）。
///
/// 返回的 `WfpFilterGuard` 在 drop 时自动清理过滤器并关闭引擎句柄。
pub fn install_wfp_filters_for_pid(pid: u32) -> Result<WfpFilterGuard, String> {
    // 当前的过滤器规范仅包含用户 SID 条件。为 PID 安装它会错误地声称
    // 进程隔离，同时影响该帐户的每个进程。保持此 API 失败关闭，
    // 直到每个过滤器都具有经过验证的 ALE 进程 ID 条件。
    return Err(format!(
        "PID-scoped WFP filters are unavailable for pid {pid}: filter specifications are user-scoped"
    ));
}

// 临时过滤器专用 GUID（与持久过滤器区分，避免冲突）
const TEMP_FILTER_KEYS: [GUID; 12] = [
    GUID::from_u128(0xa1b2c3d4_e5f6_789a_bcde_f01234567890),
    GUID::from_u128(0xb2c3d4e5_f678_9abc_def0_123456789012),
    GUID::from_u128(0xc3d4e5f6_789a_bcde_f012_345678901234),
    GUID::from_u128(0xd4e5f678_9abc_def0_1234_567890123456),
    GUID::from_u128(0xe5f6789a_bcde_f012_3456_789012345678),
    GUID::from_u128(0xf6789abc_def0_1234_5678_901234567890),
    GUID::from_u128(0x0789abcd_ef01_2345_6789_0123456789ab),
    GUID::from_u128(0x189abcde_f012_3456_7890_12345678abcd),
    GUID::from_u128(0x29abcdef_0123_4567_8901_2345678abcde),
    GUID::from_u128(0x3abcdef0_1234_5678_9012_345678abcdef),
    GUID::from_u128(0x4bcdef01_2345_6789_0123_456789abcdef),
    GUID::from_u128(0x5cdef012_3456_7890_1234_56789abcdef0),
];

/// 临时 WFP 过滤器的 RAII Guard，drop 时自动清理过滤器并关闭引擎句柄。
pub struct WfpFilterGuard {
    engine_handle: HANDLE,
    filter_keys: Vec<GUID>,
}

impl Drop for WfpFilterGuard {
    fn drop(&mut self) {
        for key in &self.filter_keys {
            let result = unsafe { FwpmFilterDeleteByKey0(self.engine_handle, key) };
            if result != 0 {
                warn!(
                    "{}",
                    t_with_params(
                        "sandbox.wfpTempFilterCleanupFailed",
                        &[("code", &format!("{:08X}", result))]
                    )
                );
            }
        }
        unsafe {
            FwpmEngineClose0(self.engine_handle);
        }
        debug!("{}", t("sandbox.wfpTempFilterCleanupSuccess"));
    }
}

/// 尝试为单个进程安装 WFP 过滤器。
///
/// 账户级持久规则不能作为单进程沙盒边界，也不能表达完整的 Disabled/Restricted
/// 策略，因此本函数绝不自动调用 `install_wfp_filters_for_account`。在真正的 PID
/// 条件实现前，受限策略会 fail-closed 并返回 `None`。
pub fn enforce_network_policy_wfp(level: NetworkAccessLevel, pid: u32) -> Option<WfpFilterGuard> {
    match level {
        NetworkAccessLevel::Disabled | NetworkAccessLevel::Restricted => {
            if !is_wfp_available() {
                debug!("{}", t("sandbox.wfpNotAvailable"));
                return None;
            }
            match install_wfp_filters_for_pid(pid) {
                Ok(guard) => Some(guard),
                Err(error) => {
                    warn!(pid, %error, "PID-scoped WFP sandbox policy is unavailable");
                    None
                }
            }
        }
        NetworkAccessLevel::Full => None,
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 辅助函数
// ─────────────────────────────────────────────────────────────────────────────

fn to_wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn ensure_success(result: u32, operation: &str) -> Result<(), String> {
    ensure_success_or(result, operation, &[])
}

fn ensure_success_or(result: u32, operation: &str, allowed: &[u32]) -> Result<(), String> {
    // windows-sys 中 WIN32_ERROR 成功为 0（ERROR_SUCCESS）
    // FWP_E_* 是 HRESULT（i32 负值），但 windows-sys 常量定义为 i32，
    // 这里用 as u32 转换比较
    let result_i32 = result as i32;
    let allowed_i32: Vec<i32> = allowed.iter().map(|&x| x as i32).collect();
    if result_i32 >= 0 || allowed_i32.contains(&result_i32) {
        Ok(())
    } else {
        Err(t_with_params(
            "sandbox.wfpOperationFailed",
            &[
                ("operation", operation),
                ("code", &format!("0x{:08X}", result)),
            ],
        ))
    }
}

fn empty_blob() -> FWP_BYTE_BLOB {
    FWP_BYTE_BLOB {
        size: 0,
        data: null_mut(),
    }
}

fn empty_value() -> FWP_VALUE0 {
    FWP_VALUE0 {
        r#type: FWP_EMPTY,
        Anonymous: unsafe { zeroed() },
    }
}

fn zero_guid() -> GUID {
    GUID::from_u128(0)
}

// ─────────────────────────────────────────────────────────────────────────────
// 测试
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::{FILTER_SPECS, TEMP_FILTER_KEYS, install_wfp_filters_for_pid};
    use std::collections::BTreeSet;

    #[test]
    fn filter_keys_are_unique() {
        let mut seen = BTreeSet::new();
        for spec in FILTER_SPECS {
            assert!(
                seen.insert(spec.key.data1),
                "duplicate filter key data1: 0x{:08X}",
                spec.key.data1
            );
        }
    }

    #[test]
    fn filter_names_are_unique() {
        let mut seen = BTreeSet::new();
        for spec in FILTER_SPECS {
            assert!(
                seen.insert(spec.name),
                "duplicate filter name: {}",
                spec.name
            );
        }
    }

    #[test]
    fn temp_filter_keys_are_unique() {
        let mut seen = BTreeSet::new();
        for key in TEMP_FILTER_KEYS.iter() {
            assert!(
                seen.insert(key.data1),
                "duplicate temp filter key data1: 0x{:08X}",
                key.data1
            );
        }
    }

    #[test]
    fn pid_filter_fails_closed_until_process_scoped_conditions_exist() {
        let error = match install_wfp_filters_for_pid(std::process::id()) {
            Ok(_) => panic!("PID-scoped WFP must not claim unsupported isolation"),
            Err(error) => error,
        };
        assert!(error.contains("PID-scoped WFP filters are unavailable"));
    }
}
