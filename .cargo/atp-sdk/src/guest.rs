//! WASM 插件调用桥接
//!
//! 职责：
//!   1. 封装宿主导入与插件缓冲区的分配、分发和回收。
//!
//! 约束：
//!   - 所有权由 ABI 确定，请求和响应各自分配，均由宿主调用插件分配器回收。

use alloc::alloc::{alloc_zeroed, dealloc};
use core::{alloc::Layout, slice};

use serde::{Serialize, de::DeserializeOwned};

use crate::{
    AtpPlugin,
    abi::{AbiError, AbiResponse, GetGmToolsInput, MAX_PAYLOAD_BYTES, OpCode, pack_buffer},
};

#[link(wasm_import_module = "atp")]
unsafe extern "C" {
    fn host_rng_next_u64() -> u64;
    fn host_log(level: i32, ptr: i32, len: i32);
}

/// 从受宿主管理的随机流读取一个值。
pub(crate) fn next_u64() -> u64 {
    // 安全性：这是无参数导入，随机源是否可用由宿主按操作检查。
    unsafe { host_rng_next_u64() }
}

/// 向宿主同步发送受限的 UTF-8 文本。
pub(crate) fn log(level: i32, message: &str) {
    let end = message.floor_char_boundary(crate::abi::MAX_LOG_BYTES.min(message.len()));
    if end != 0 {
        // 安全性：文本在宿主同步读取期间保持有效，长度以 UTF-8 字节计。
        unsafe { host_log(level, message.as_ptr() as i32, end as i32) }
    }
}

fn buffer_layout(len: i32) -> Option<Layout> {
    let len = usize::try_from(len).ok()?;
    (1..=MAX_PAYLOAD_BYTES)
        .contains(&len)
        .then(|| Layout::array::<u8>(len).expect("受限字节缓冲区必能分配布局"))
}

/// 为宿主分配有效的零初始化字节缓冲区，零表示失败。
pub fn allocate(len: i32) -> i32 {
    match buffer_layout(len) {
        // 安全性：布局具有非零大小，且按 u8 对齐。
        Some(layout) => unsafe { alloc_zeroed(layout) as i32 },
        None => 0,
    }
}

/// 回收仍归本插件分配器所有的字节缓冲区。
///
/// # Safety
///
/// 非零指针与有效长度必须来自本实例尚未释放的 ABI 缓冲区，长度等于分配长度。
pub unsafe fn release(ptr: i32, len: i32) {
    if ptr != 0
        && let Some(layout) = buffer_layout(len)
    {
        // 安全性：由调用方保证指针、布局与原分配一致，且未被提前释放。
        unsafe { dealloc(ptr as *mut u8, layout) }
    }
}

/// 调度一个插件调用，返回由宿主回收的响应缓冲区。
///
/// # Safety
///
/// 非零指针及有效长度必须标识本实例分配的、在本次调用内有效的请求缓冲区。
pub unsafe fn dispatch<P: AtpPlugin + Default>(op: i32, ptr: i32, len: i32) -> u64 {
    if ptr == 0 || buffer_layout(len).is_none() {
        return encode(Err::<(), _>(AbiError::new(
            "invalid_request",
            "请求缓冲区无效",
        )));
    }
    // 安全性：调用方保证该请求字节区间有效，且在调度结束前不修改它。
    let bytes = unsafe { slice::from_raw_parts(ptr as *const u8, len as usize) };
    let op = match OpCode::try_from(op) {
        Ok(op) => op,
        Err(error) => return encode(Err::<(), _>(error)),
    };
    let plugin = P::default();
    match op {
        OpCode::InitGame => invoke(bytes, |input| plugin.init_game(input, &mut crate::HostRng)),
        OpCode::ProjectView => invoke(bytes, |input| plugin.project_view(input)),
        OpCode::ValidateAction => invoke(bytes, |input| plugin.validate_action(input)),
        OpCode::ApplyAction => invoke(bytes, |input| {
            plugin.apply_action(input, &mut crate::HostRng)
        }),
        OpCode::CheckVictory => invoke(bytes, |input| plugin.check_victory(input)),
        OpCode::GetFallbackAction => invoke(bytes, |input| plugin.get_fallback_action(input)),
        OpCode::GetGmTools => invoke(bytes, |_: GetGmToolsInput| plugin.get_gm_tools()),
        OpCode::QueryAgentContext => invoke(bytes, |input| plugin.query_agent_context(input)),
        OpCode::ProjectPresentation => invoke(bytes, |input| plugin.project_presentation(input)),
    }
}

fn invoke<I: DeserializeOwned, O: Serialize>(
    bytes: &[u8],
    call: impl FnOnce(I) -> Result<O, AbiError>,
) -> u64 {
    let input = serde_json::from_slice(bytes)
        .map_err(|error| AbiError::new("invalid_request", alloc::format!("{error}")));
    encode(input.and_then(call))
}

fn encode<T: Serialize>(result: Result<T, AbiError>) -> u64 {
    let response = serde_json::to_vec(&AbiResponse::from(result));
    let bytes = match response {
        Ok(bytes) if bytes.len() <= MAX_PAYLOAD_BYTES => bytes,
        Ok(_) => return encode_failure("response_too_large", "响应字节数超过限制"),
        Err(_) => return encode_failure("invalid_response", "响应无法序列化"),
    };
    export(bytes)
}

fn encode_failure(code: &str, message: &str) -> u64 {
    serde_json::to_vec(&AbiResponse::<()>::from(Err(AbiError::new(code, message))))
        .map_or(0, export)
}

fn export(bytes: alloc::vec::Vec<u8>) -> u64 {
    let len = bytes.len() as u32;
    // 装箱后切片的分配长度等于字节数，宿主可用相同布局回收。
    let ptr = alloc::boxed::Box::into_raw(bytes.into_boxed_slice()) as *mut u8 as u32;
    pack_buffer(ptr, len)
}
