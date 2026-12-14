//! Linux Bubblewrap (bwrap) 沙箱配置文件生成器。
//!
//! 本模块提供生成 bwrap 命令参数的工具，可细粒度控制命名空间、文件系统和网络隔离。

use std::path::PathBuf;

/// 用于 Linux 进程隔离的 Bubblewrap 参数构建器。
#[derive(Debug, Clone)]
pub struct BwrapProfileBuilder {
    /// 绑定挂载（读写）。
    bind_rw: Vec<(PathBuf, PathBuf)>,
    /// 绑定挂载（只读）。
    bind_ro: Vec<(PathBuf, PathBuf)>,
    /// 位于读写绑定之上、必须保持只读的路径（仅当路径存在时生效）。
    protected_ro: Vec<PathBuf>,
    /// 临时目录。
    tmpfs: Vec<String>,
    /// 是否取消共享所有命名空间。
    unshare_all: bool,
    /// 是否共享网络（覆盖 unshare-all）。
    share_net: bool,
    /// 是否取消共享用户命名空间。
    unshare_user: bool,
    /// 是否随父进程死亡。
    die_with_parent: bool,
    /// 是否创建新会话。
    new_session: bool,
    /// 自定义参数。
    custom_args: Vec<String>,
    /// 要丢弃的能力。
    caps_drop: Vec<String>,
    /// 要保留的能力。
    caps_keep: Vec<String>,
}

impl BwrapProfileBuilder {
    /// 创建新的 bwrap 配置文件构建器。
    pub fn new() -> Self {
        Self {
            bind_rw: Vec::new(),
            bind_ro: Vec::new(),
            protected_ro: Vec::new(),
            tmpfs: Vec::new(),
            unshare_all: true,
            share_net: false,
            unshare_user: false,
            die_with_parent: true,
            new_session: true,
            custom_args: Vec::new(),
            caps_drop: Vec::new(),
            caps_keep: Vec::new(),
        }
    }

    /// 创建只读配置文件构建器。
    pub fn read_only(work_paths: Vec<PathBuf>) -> Self {
        let mut builder = Self::new();
        for path in work_paths {
            builder = builder.bind_ro(&path, &path);
        }
        builder
    }

    /// 创建具有写入权限的工作区配置文件构建器。
    pub fn workspace(work_paths: Vec<PathBuf>, network: bool) -> Self {
        let mut builder = Self::new();
        for path in work_paths {
            builder = builder.bind_rw(&path, &path);
        }
        builder.share_net = network;
        builder
    }

    /// 创建无限制的配置文件构建器（危险）。
    pub fn unrestricted() -> Self {
        Self::new().with_unshare_all(false).with_share_net(true)
    }

    /// 添加读写绑定挂载。
    pub fn bind_rw(mut self, src: impl Into<PathBuf>, dest: impl Into<PathBuf>) -> Self {
        self.bind_rw.push((src.into(), dest.into()));
        self
    }

    /// 添加只读绑定挂载。
    pub fn bind_ro(mut self, src: impl Into<PathBuf>, dest: impl Into<PathBuf>) -> Self {
        self.bind_ro.push((src.into(), dest.into()));
        self
    }

    /// 在读写绑定之上叠加只读保护。路径必须位于某个读写绑定内才有意义；
    /// 不存在的路径在 `build_args` 中跳过（bwrap 对不存在的目标会失败）。
    pub fn protect_ro(mut self, path: impl Into<PathBuf>) -> Self {
        self.protected_ro.push(path.into());
        self
    }

    /// 添加 tmpfs 挂载。
    pub fn tmpfs(mut self, path: impl Into<String>) -> Self {
        self.tmpfs.push(path.into());
        self
    }

    /// 启用或禁用取消共享全部。
    pub fn with_unshare_all(mut self, unshare: bool) -> Self {
        self.unshare_all = unshare;
        self
    }

    /// 启用或禁用网络共享。
    pub fn with_share_net(mut self, share: bool) -> Self {
        self.share_net = share;
        self
    }

    /// 启用或禁用用户命名空间取消共享。
    pub fn with_unshare_user(mut self, unshare: bool) -> Self {
        self.unshare_user = unshare;
        self
    }

    /// 启用或禁用随父进程死亡。
    pub fn with_die_with_parent(mut self, die: bool) -> Self {
        self.die_with_parent = die;
        self
    }

    /// 启用或禁用新会话。
    pub fn with_new_session(mut self, new: bool) -> Self {
        self.new_session = new;
        self
    }

    /// 丢弃能力。
    pub fn drop_cap(mut self, cap: impl Into<String>) -> Self {
        self.caps_drop.push(cap.into());
        self
    }

    /// 保留能力。
    pub fn keep_cap(mut self, cap: impl Into<String>) -> Self {
        self.caps_keep.push(cap.into());
        self
    }

    /// 添加自定义参数。
    pub fn custom_arg(mut self, arg: impl Into<String>) -> Self {
        self.custom_args.push(arg.into());
        self
    }

    /// 构建 bwrap 参数。
    pub fn build_args(&self) -> Vec<String> {
        let mut args = Vec::new();

        // 命名空间隔离
        if self.unshare_all {
            args.push("--unshare-all".to_string());
        } else {
            if self.unshare_user {
                args.push("--unshare-user".to_string());
            }
            args.push("--unshare-pid".to_string());
            args.push("--unshare-ipc".to_string());
            args.push("--unshare-cgroup".to_string());
        }

        // 网络
        if self.share_net && self.unshare_all {
            args.push("--share-net".to_string());
        }

        // 进程生命周期
        if self.die_with_parent {
            args.push("--die-with-parent".to_string());
        }

        if self.new_session {
            args.push("--new-session".to_string());
        }

        let mut created_dirs = std::collections::BTreeSet::new();
        for (_, destination) in self.bind_rw.iter().chain(self.bind_ro.iter()) {
            add_parent_directories(&mut args, destination, &mut created_dirs);
        }

        // 先处理只读绑定（系统目录及附加目录）
        // 系统目录（自动添加，始终存在）
        for path in ["/usr", "/lib", "/lib64", "/bin", "/etc"] {
            args.push("--ro-bind-try".to_string());
            args.push(path.to_string());
            args.push(path.to_string());
        }

        // 附加只读绑定（来自 policy.readable_roots）
        for (src, dest) in &self.bind_ro {
            args.push("--ro-bind".to_string());
            args.push(src.display().to_string());
            args.push(dest.display().to_string());
        }

        // 读写绑定最后（因此当路径同时出现在 readable_roots 和 writable_roots 中时，
        // 它们会覆盖 --ro-bind）
        for (src, dest) in &self.bind_rw {
            args.push("--bind".to_string());
            args.push(src.display().to_string());
            args.push(dest.display().to_string());
        }

        // 受保护子路径：在读写绑定之后以只读重新绑定，覆盖其可写性。
        // 仅对已存在的路径生效（bwrap 无法为不存在的目标挂载）。
        // 路径是读写绑定下的子路径，bwrap 会在同一挂载点上叠加只读视图。
        for path in &self.protected_ro {
            if path.exists() {
                args.push("--ro-bind".to_string());
                args.push(path.display().to_string());
                args.push(path.display().to_string());
            }
        }

        // Dev 和 proc
        args.push("--dev".to_string());
        args.push("/dev".to_string());
        args.push("--proc".to_string());
        args.push("/proc".to_string());

        // 临时文件系统
        args.push("--tmpfs".to_string());
        args.push("/tmp".to_string());
        for path in &self.tmpfs {
            args.push("--tmpfs".to_string());
            args.push(path.clone());
        }

        // 能力
        for capability in &self.caps_drop {
            args.push("--cap-drop".to_string());
            args.push(capability.clone());
        }
        for capability in &self.caps_keep {
            args.push("--cap-add".to_string());
            args.push(capability.clone());
        }

        // 自定义参数
        args.extend(self.custom_args.iter().cloned());

        // 命令分隔符
        args.push("--".to_string());

        args
    }

    /// 构建包含可执行文件和参数的完整命令。
    pub fn build_command(&self, executable: &str, exec_args: &[&str]) -> Vec<String> {
        let mut args = self.build_args();
        args.push(executable.to_string());
        args.extend(exec_args.iter().map(|s| s.to_string()));
        args
    }
}

fn add_parent_directories(
    args: &mut Vec<String>,
    destination: &std::path::Path,
    created: &mut std::collections::BTreeSet<PathBuf>,
) {
    let mut parents = destination.ancestors().skip(1).collect::<Vec<_>>();
    parents.reverse();
    for parent in parents {
        if parent.as_os_str().is_empty() || parent == std::path::Path::new("/") {
            continue;
        }
        let parent = parent.to_path_buf();
        if created.insert(parent.clone()) {
            args.push("--dir".to_string());
            args.push(parent.display().to_string());
        }
    }
}

impl Default for BwrapProfileBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// 预定义的 bwrap 配置文件。
pub mod presets {
    use super::*;
    use std::path::PathBuf;

    /// 创建用于查看文件的只读配置文件。
    pub fn read_only(readable_roots: Vec<PathBuf>) -> Vec<String> {
        BwrapProfileBuilder::read_only(readable_roots).build_args()
    }

    /// 创建用于在项目内编辑的工作区配置文件。
    pub fn workspace(workspace_root: PathBuf, network: bool) -> Vec<String> {
        BwrapProfileBuilder::workspace(vec![workspace_root], network).build_args()
    }

    /// 创建具有更宽松设置的开发配置文件。
    pub fn development(workspace_root: PathBuf) -> Vec<String> {
        BwrapProfileBuilder::workspace(vec![workspace_root.clone()], true)
            .bind_ro(PathBuf::from("/usr/local"), PathBuf::from("/usr/local"))
            .bind_ro(PathBuf::from("/opt"), PathBuf::from("/opt"))
            .build_args()
    }

    /// 创建用于运行测试的测试配置文件。
    pub fn testing(workspace_root: PathBuf) -> Vec<String> {
        BwrapProfileBuilder::workspace(vec![workspace_root.clone()], true)
            .with_die_with_parent(true)
            .build_args()
    }

    /// 创建用于简单命令的最小配置文件。
    pub fn minimal() -> Vec<String> {
        BwrapProfileBuilder::new()
            .with_unshare_all(false)
            .build_args()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_read_only_profile() {
        let args = BwrapProfileBuilder::read_only(vec![PathBuf::from("/workspace")]).build_args();

        assert!(args.contains(&"--unshare-all".to_string()));
        assert!(
            args.windows(3)
                .any(|window| window == ["--ro-bind", "/workspace", "/workspace"])
        );
    }

    #[test]
    fn test_disabled_network_profile_unshares_network_namespace() {
        // Disabled network: --unshare-all (which includes the net namespace) and
        // no --share-net. The Linux backend only adds --share-net for Full.
        let args = BwrapProfileBuilder::new()
            .with_unshare_all(true)
            .with_share_net(false)
            .build_args();
        assert!(args.contains(&"--unshare-all".to_string()));
        assert!(!args.contains(&"--share-net".to_string()));
    }

    #[test]
    fn test_workspace_profile() {
        let args =
            BwrapProfileBuilder::workspace(vec![PathBuf::from("/workspace")], true).build_args();

        assert!(args.contains(&"--share-net".to_string()));
        assert!(
            args.windows(3)
                .any(|window| window == ["--bind", "/workspace", "/workspace"])
        );
    }

    #[test]
    fn test_full_command() {
        let args = BwrapProfileBuilder::new().build_command("ls", &["-la", "/workspace"]);

        assert!(args.contains(&"--".to_string()));
        assert!(args.contains(&"ls".to_string()));
        assert!(args.contains(&"-la".to_string()));
    }

    #[test]
    fn test_capabilities() {
        let args = BwrapProfileBuilder::new()
            .drop_cap("CAP_NET_RAW")
            .keep_cap("CAP_NET_BIND_SERVICE")
            .build_args();

        assert!(args.iter().any(|a| a == "--cap-drop"));
        assert!(args.iter().any(|a| a == "--cap-add"));
    }

    #[test]
    fn protected_ro_overlay_follows_writable_bind_and_skips_missing_paths() {
        let existing = std::env::temp_dir();
        let missing = PathBuf::from("/definitely/not/present/.poem");
        let args = BwrapProfileBuilder::new()
            .bind_rw(existing.clone(), existing.clone())
            .protect_ro(existing.join(".git").join("hooks"))
            .protect_ro(missing.clone())
            .build_args();

        let rw_pos = args
            .windows(3)
            .position(|w| w[0] == "--bind" && w[1] == existing.display().to_string())
            .expect("writable bind present");
        let ro_target = existing.join(".git").join("hooks").display().to_string();
        // 不存在的 .git/hooks 不会被 ro-bind（bwrap 无法挂载不存在目标）。
        if existing.join(".git").join("hooks").exists() {
            let ro_pos = args
                .windows(3)
                .position(|w| w[0] == "--ro-bind" && w[1] == ro_target)
                .expect("ro overlay present");
            assert!(ro_pos > rw_pos, "ro overlay must follow the writable bind");
        }
        assert!(
            !args.iter().any(|a| a.contains("/definitely/not/present")),
            "missing protected path must be skipped"
        );
    }

    #[test]
    fn bind_arguments_use_native_bwrap_token_shape() {
        let args = BwrapProfileBuilder::new()
            .bind_rw("/workspace", "/workspace")
            .bind_ro("/shared", "/shared")
            .build_args();
        assert!(
            args.windows(3)
                .any(|window| window == ["--bind", "/workspace", "/workspace"])
        );
        assert!(
            args.windows(3)
                .any(|window| window == ["--ro-bind", "/shared", "/shared"])
        );
        assert!(!args.iter().any(|argument| argument.starts_with("--bind=")));
        assert_eq!(
            args.iter()
                .filter(|argument| argument.as_str() == "--")
                .count(),
            1
        );
    }
}
