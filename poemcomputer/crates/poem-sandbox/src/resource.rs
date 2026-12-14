//! 资源限制模块。
//!
//! 内存、CPU、文件大小限制。

use crate::{ResourceQuota, SandboxError};
use std::time::Instant;

/// 资源使用跟踪器。
///
/// 跟踪和限制资源使用。
#[derive(Debug)]
pub struct ResourceTracker {
    /// 资源配额。
    quota: ResourceQuota,
    /// 当前内存使用（字节）。
    current_memory: u64,
    /// 当前打开文件数。
    open_files: u32,
    /// 当前子进程数。
    processes: u32,
    /// 开始时间。
    start_time: Instant,
}

impl ResourceTracker {
    /// 创建资源跟踪器。
    ///
    /// `quota` 是资源配额。
    pub fn new(quota: ResourceQuota) -> Self {
        Self {
            quota,
            current_memory: 0,
            open_files: 0,
            processes: 0,
            start_time: Instant::now(),
        }
    }

    /// 请求分配内存。
    ///
    /// `bytes` 是请求的字节数；返回是否允许。
    pub fn request_memory(&mut self, bytes: u64) -> Result<(), SandboxError> {
        let requested_memory = self
            .current_memory
            .checked_add(bytes)
            .ok_or_else(|| SandboxError::ResourceExceeded("内存计数溢出".to_string()))?;
        if requested_memory > self.quota.max_memory {
            return Err(SandboxError::ResourceExceeded(format!(
                "内存超限: 请求 {} 字节，已用 {} 字节，上限 {} 字节",
                bytes, self.current_memory, self.quota.max_memory
            )));
        }
        self.current_memory = requested_memory;
        Ok(())
    }

    /// 释放内存。
    ///
    /// `bytes` 是释放的字节数。
    pub fn release_memory(&mut self, bytes: u64) {
        self.current_memory = self.current_memory.saturating_sub(bytes);
    }

    /// 请求打开文件。
    pub fn request_file_open(&mut self) -> Result<(), SandboxError> {
        if self.open_files >= self.quota.max_open_files {
            return Err(SandboxError::ResourceExceeded(format!(
                "打开文件数超限: 已打开 {}，上限 {}",
                self.open_files, self.quota.max_open_files
            )));
        }
        self.open_files += 1;
        Ok(())
    }

    /// 关闭文件。
    pub fn close_file(&mut self) {
        self.open_files = self.open_files.saturating_sub(1);
    }

    /// 请求创建子进程。
    pub fn request_process(&mut self) -> Result<(), SandboxError> {
        if self.processes >= self.quota.max_processes {
            return Err(SandboxError::ResourceExceeded(format!(
                "子进程数超限: 已有 {}，上限 {}",
                self.processes, self.quota.max_processes
            )));
        }
        self.processes += 1;
        Ok(())
    }

    /// 结束子进程。
    pub fn finish_process(&mut self) {
        self.processes = self.processes.saturating_sub(1);
    }

    /// 检查 wall-clock 时间是否超限。
    ///
    /// 注意：当前实现基于 `Instant::now()` wall-clock elapsed，
    /// 并非真实 CPU 时间。计划未来接入 `std::time::Instant` 时已
    /// 预留此名称，避免与真实 CPU 时间混淆。
    pub fn check_wall_time(&self) -> Result<(), SandboxError> {
        if self.start_time.elapsed() > self.quota.max_cpu_time {
            return Err(SandboxError::ResourceExceeded(format!(
                "wall-clock 时间超限: 已用 {:?}，上限 {:?}",
                self.start_time.elapsed(),
                self.quota.max_cpu_time
            )));
        }
        Ok(())
    }

    /// 获取当前资源使用情况。
    pub fn current_usage(&self) -> crate::ResourceUsage {
        crate::ResourceUsage {
            memory: self.current_memory,
            open_files: self.open_files,
            processes: self.processes,
            cpu_time: self.start_time.elapsed(),
        }
    }

    /// 渲染资源使用状态。
    pub fn render_status(&self) -> String {
        format!(
            "资源使用: memory={}/{} bytes, files={}/{}, processes={}/{}, cpu={:?}/{:?}",
            self.current_memory,
            self.quota.max_memory,
            self.open_files,
            self.quota.max_open_files,
            self.processes,
            self.quota.max_processes,
            self.start_time.elapsed(),
            self.quota.max_cpu_time
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验内存限制。
    #[test]
    fn memory_limit() {
        let quota = ResourceQuota {
            max_memory: 1024,
            ..Default::default()
        };
        let mut tracker = ResourceTracker::new(quota);
        assert!(tracker.request_memory(512).is_ok());
        assert!(tracker.request_memory(600).is_err());
    }

    /// 校验内存释放。
    #[test]
    fn memory_release() {
        let quota = ResourceQuota {
            max_memory: 1024,
            ..Default::default()
        };
        let mut tracker = ResourceTracker::new(quota);
        tracker.request_memory(1024).unwrap();
        tracker.release_memory(512);
        assert!(tracker.request_memory(512).is_ok());
    }

    /// 校验文件数限制。
    #[test]
    fn file_limit() {
        let quota = ResourceQuota {
            max_open_files: 2,
            ..Default::default()
        };
        let mut tracker = ResourceTracker::new(quota);
        assert!(tracker.request_file_open().is_ok());
        assert!(tracker.request_file_open().is_ok());
        assert!(tracker.request_file_open().is_err());
    }

    /// 校验进程数限制。
    #[test]
    fn process_limit() {
        let quota = ResourceQuota {
            max_processes: 1,
            ..Default::default()
        };
        let mut tracker = ResourceTracker::new(quota);
        assert!(tracker.request_process().is_ok());
        assert!(tracker.request_process().is_err());
    }

    /// 校验资源使用情况。
    #[test]
    fn resource_usage() {
        let quota = ResourceQuota::default();
        let mut tracker = ResourceTracker::new(quota);
        tracker.request_memory(1024).unwrap();
        tracker.request_file_open().unwrap();
        let usage = tracker.current_usage();
        assert_eq!(usage.memory, 1024);
        assert_eq!(usage.open_files, 1);
    }
}
