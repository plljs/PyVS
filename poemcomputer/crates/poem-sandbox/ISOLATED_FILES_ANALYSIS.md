# Sandbox 孤立文件分析报告

## 结论：这些文件不应该删除！

经过深入分析，发现 `resource.rs`, `guard.rs`, `executor.rs` 是**有价值的功能代码**，只是因为没有在 `lib.rs` 中声明模块而成为孤立文件。

---

## 文件分析

### 1. resource.rs - 资源限制跟踪器 ✅ 有价值

**功能**：
- 内存使用跟踪和限制
- 打开文件数跟踪和限制  
- 子进程数跟踪和限制
- CPU 时间跟踪和限制
- 完整的测试用例

**缺失类型**：
- `ResourceQuota` - 资源配额配置
- `ResourceUsage` - 当前资源使用情况

**价值评估**：⭐⭐⭐⭐⭐ 
- 这是沙箱的核心功能，用于限制资源使用防止恶意插件耗尽系统资源

---

### 2. guard.rs - 路径守卫 ✅ 有价值

**功能**：
- 运行时检查文件访问是否在沙箱边界内
- 支持工作区路径限制
- 支持额外允许路径
- 支持只读/读写/完全访问权限
- 自动允许临时目录
- 完整的测试用例（包括Windows路径）

**缺失类型**：
- `FsPermission` - 文件系统权限枚举
- `path_is_under` - 路径前缀检查函数

**价值评估**：⭐⭐⭐⭐⭐
- 这是沙箱的核心安全功能，防止路径遍历攻击

---

### 3. executor.rs - 沙箱执行器 ✅ 最有价值

**功能**：
- **真实的 OS 级进程隔离**（而非仅判定）
- 跨平台支持：
  - Linux: bubblewrap (bwrap) + Landlock LSM
  - Windows: 受限令牌 + Job Object
  - macOS: Seatbelt (sandbox-exec)
- 后端自动检测和选择
- 执行历史记录
- 完整的测试用例

**缺失类型**：
- `Sandbox` - 沙箱核心结构
- `SandboxConfig` - 沙箱配置
- `NetworkPermission` - 网络权限枚举
- `ResourceUsage` - 资源使用情况

**价值评估**：⭐⭐⭐⭐⭐⭐ (最高价值)
- 这是沙箱系统最重要的组件，实现了真正的操作系统级隔离

---

## 与现有代码的关系

### common.rs 中已有的类型

| common.rs 类型 | 孤立文件需要的类型 | 关系 |
|----------------|-------------------|------|
| `FsAccessLevel` | `FsPermission` | **相似但不同命名** |
| `NetworkAccessLevel` | `NetworkPermission` | **相似但不同命名** |
| `SandboxPolicy` | `SandboxConfig` | **功能重叠，可合并** |
| `SandboxResult` (common.rs) | `SandboxResult` (executor.rs) | **结构不同** |
| `SandboxBackend` (common.rs) | `SandboxBackend` (executor.rs) | **定义不同** |

### 问题：类型冲突

孤立文件和 common.rs 定义了**不同的类型**，但概念相似：

1. **FsAccessLevel vs FsPermission**：
   - common.rs: `None, ReadOnly, ReadWrite, Full`
   - guard.rs: `ReadOnly, ReadWrite, FullAccess`
   
2. **SandboxBackend 冲突**：
   - common.rs: `None, MacosSeatbelt, LinuxLandlock, LinuxBubblewrap, WindowsJobObject`
   - executor.rs: `None, Bwrap, Landlock, RestrictedToken, JobObject, Seatbelt`

---

## 正确的修复方案

### 方案：整合而非删除

1. **修改孤立文件以使用 common.rs 的类型**
2. **在 lib.rs 中声明这些模块**
3. **导出有用的功能**

### 具体步骤

#### 步骤 1：修改 resource.rs 使用 common.rs 类型

```rust
// 添加 ResourceQuota 和 ResourceUsage 定义到 common.rs
pub struct ResourceQuota {
    pub max_memory: u64,
    pub max_open_files: u32,
    pub max_processes: u32,
    pub max_cpu_time: Duration,
}

pub struct ResourceUsage {
    pub memory: u64,
    pub open_files: u32,
    pub processes: u32,
    pub cpu_time: Duration,
}
```

#### 步骤 2：修改 guard.rs 使用 FsAccessLevel

```rust
// 将 FsPermission 改为使用 common.rs 的 FsAccessLevel
use crate::common::FsAccessLevel;

// 原来的 FsPermission::ReadOnly -> FsAccessLevel::ReadOnly
// 原来的 FsPermission::ReadWrite -> FsAccessLevel::ReadWrite
// 原来的 FsPermission::FullAccess -> FsAccessLevel::Full
```

#### 步骤 3：修改 executor.rs 使用 common.rs 类型

```rust
// 使用 common.rs 的 SandboxBackend 和 SandboxPolicy
use crate::common::{SandboxBackend, SandboxPolicy, SandboxResult};

// 删除 executor.rs 中的 SandboxBackend 定义
// 使用 common.rs 的 SandboxBackend
```

#### 步骤 4：添加 path_is_under 函数到 common.rs

```rust
/// Check if a path is under a root path.
pub fn path_is_under(path: &str, root: &str) -> bool {
    // Normalize paths
    let path = path.replace('\\', "/");
    let root = root.replace('\\', "/");
    
    path.starts_with(&root) || 
    path.starts_with(&format!("{}/", root.trim_end_matches('/')))
}
```

#### 步骤 5：在 lib.rs 中声明模块

```rust
// lib.rs
pub mod resource;
pub mod guard;
pub mod executor;

pub use resource::{ResourceTracker, ResourceUsage};
pub use guard::PathGuard;
pub use executor::SandboxExecutor;
```

---

## 修复优先级

| 优先级 | 任务 | 说明 |
|--------|------|------|
| P0 | 添加缺失类型到 common.rs | ResourceQuota, ResourceUsage, path_is_under |
| P1 | 修改孤立文件使用 common.rs 类型 | 解决类型冲突 |
| P1 | 在 lib.rs 声明模块 | 激活这些功能 |
| P2 | 整合 executor.rs 与 manager.rs | 避免功能重复 |

---

## 总结

**不要删除这些文件！** 它们是沙箱系统的重要组成部分：

- `resource.rs`: 资源限制 - 安全必要
- `guard.rs`: 路径守卫 - 安全必要  
- `executor.rs`: OS级隔离 - 核心功能

正确的做法是**整合这些代码**到现有架构中，让它们成为沙箱系统的完整功能。

---

*分析完成: 2026-06-27*