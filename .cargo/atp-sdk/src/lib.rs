//! Rust 插件开发工具库入口
//!
//! 职责：
//!   1. 为 WASM 插件接入宿主 ABI 提供 SDK 入口。
//!
//! 约束：
//!   - 插件目标为无 WASI 的 `wasm32-unknown-unknown`，并只使用宿主授权的导入。

#![no_std]

extern crate alloc;

use alloc::vec::Vec;
use core::ops::Range;

use abi::{
    AbiError, AgentQueryResult, ApplyActionInput, ApplyActionOutput, CheckVictoryInput,
    FallbackActionInput, GameAction, InitGameInput, InitGameOutput, Presentation,
    ProjectPresentationInput, ProjectViewInput, ProjectedView, QueryAgentContextInput, ToolSpec,
    ValidateActionInput, ValidationResult, VictoryResult,
};

/// 插件和宿主共用的操作编号、载荷和符号约定。
pub mod abi;
/// 链式桌面演出脚本构建器。
pub mod presentation;
mod wire;

pub use presentation::{CueBuilder, PresentationBuilder};

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
#[doc(hidden)]
pub mod guest;

/// 插件的确定性随机源；宿主与原生测试可提供同一条随机流。
pub trait PluginRng {
    /// 读取随机流中的下一个 64 位整数。
    fn next_u64(&mut self) -> u64;

    /// 均匀采样左闭右开区间，空区间会触发 panic。
    fn gen_range_usize(&mut self, range: Range<usize>) -> usize {
        assert!(range.start < range.end, "随机采样区间不能为空");
        let width = (range.end - range.start) as u64;
        let threshold = width.wrapping_neg() % width;
        loop {
            let sample = self.next_u64();
            if sample >= threshold {
                return range.start + (sample % width) as usize;
            }
        }
    }

    /// 按固定的 Fisher–Yates 顺序原地洗牌。
    fn shuffle<T>(&mut self, values: &mut [T])
    where
        Self: Sized,
    {
        for index in (1..values.len()).rev() {
            values.swap(index, self.gen_range_usize(0..index + 1));
        }
    }
}

/// 用宿主提供的确定性随机数运行 WASM 插件。
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
#[derive(Default)]
pub struct HostRng;

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
impl PluginRng for HostRng {
    fn next_u64(&mut self) -> u64 {
        guest::next_u64()
    }
}

/// 不持有跨调用状态的桌游规则，随机源仅传入开局和动作执行。
pub trait AtpPlugin {
    /// 用房间的随机流创建初始状态、身份与事件。
    fn init_game(
        &self,
        input: InitGameInput,
        rng: &mut impl PluginRng,
    ) -> Result<InitGameOutput, AbiError>;

    /// 裁剪查看者可接收的字段、动作与界面指令。
    fn project_view(&self, input: ProjectViewInput) -> Result<ProjectedView, AbiError>;

    /// 校验动作并返回可用于纠错的结果。
    fn validate_action(&self, input: ValidateActionInput) -> Result<ValidationResult, AbiError>;

    /// 计算动作提交后的权威状态与带可见范围的事件。
    fn apply_action(
        &self,
        input: ApplyActionInput,
        rng: &mut impl PluginRng,
    ) -> Result<ApplyActionOutput, AbiError>;

    /// 判断是否结束对局。
    fn check_victory(&self, input: CheckVictoryInput) -> Result<Option<VictoryResult>, AbiError>;

    /// 为需要行动的席位提供兜底动作，默认返回空动作。
    fn get_fallback_action(
        &self,
        _input: FallbackActionInput,
    ) -> Result<Option<GameAction>, AbiError> {
        Ok(None)
    }

    /// 声明可用的主持人工具，默认返回空列表。
    fn get_gm_tools(&self) -> Result<Vec<ToolSpec>, AbiError> {
        Ok(Vec::new())
    }

    /// 按本席权限查询已解锁的资料，默认不提供任何资源。
    fn query_agent_context(
        &self,
        _input: QueryAgentContextInput,
    ) -> Result<Option<AgentQueryResult>, AbiError> {
        Ok(None)
    }

    /// 基于本步已裁剪的可见事件生成可选桌面演出脚本，默认返回空。
    fn project_presentation(
        &self,
        _input: ProjectPresentationInput,
    ) -> Result<Option<Presentation>, AbiError> {
        Ok(None)
    }
}

/// 日志的诊断等级，编号与 ABI 一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum LogLevel {
    /// 无法完成的操作。
    Error = 0,
    /// 可继续处理的异常。
    Warn = 1,
    /// 常规运行信息。
    Info = 2,
    /// 规则开发调试信息。
    Debug = 3,
    /// 详细诊断信息。
    Trace = 4,
}

/// 同步发送受限的 UTF-8 诊断日志；原生调用直接返回。
pub fn host_log(_level: LogLevel, _message: &str) {
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    guest::log(_level as i32, _message);
}

/// 为实现 `AtpPlugin + Default` 的类型生成 WASM 导出。
///
/// 最终产物由插件 crate 以 `cdylib` 和 `wasm32-unknown-unknown` 链接，
/// 链接器导出 `memory`，并由插件提供全局分配器。
#[macro_export]
macro_rules! export_plugin {
    ($plugin:ty $(,)?) => {
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        #[unsafe(no_mangle)]
        /// 分配供宿主写入请求的字节缓冲区。
        pub extern "C" fn atp_alloc(len: i32) -> i32 {
            $crate::guest::allocate(len)
        }

        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        #[unsafe(no_mangle)]
        /// 回收由当前实例分配的缓冲区。
        ///
        /// # Safety
        ///
        /// 有效非零指针和长度必须匹配当前实例尚未回收的原始分配。
        pub unsafe extern "C" fn atp_free(ptr: i32, len: i32) {
            // 安全性：调用方按 ABI 保证分配的所有权与长度。
            unsafe { $crate::guest::release(ptr, len) }
        }

        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        #[unsafe(no_mangle)]
        /// 调度规则操作并返回响应缓冲区的指针与长度。
        ///
        /// # Safety
        ///
        /// 有效非零请求指针和长度必须标识当前实例仍持有的缓冲区。
        pub unsafe extern "C" fn atp_call(op_code: i32, req_ptr: i32, req_len: i32) -> u64 {
            // 安全性：调用方按 ABI 保证请求缓冲区在调用期间有效。
            unsafe { $crate::guest::dispatch::<$plugin>(op_code, req_ptr, req_len) }
        }
    };
}
