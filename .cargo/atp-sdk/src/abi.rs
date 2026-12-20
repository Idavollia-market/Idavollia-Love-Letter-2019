//! WASM 线性内存 ABI
//!
//! 职责：
//!   1. 固定宿主符号、操作编号和 JSON 载荷，供 SDK 与运行时共用。
//!   2. 定义请求和响应缓冲区的长度限制与指针编码。

use alloc::{collections::BTreeMap, string::String, vec::Vec};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::wire::*;

/// 唯一允许的宿主导入模块。
pub const HOST_MODULE: &str = "atp";
/// 确定性随机源导入符号。
pub const HOST_RNG: &str = "host_rng_next_u64";
/// 诊断日志导入符号。
pub const HOST_LOG: &str = "host_log";
/// 插件线性内存导出符号。
pub const MEMORY: &str = "memory";
/// 插件缓冲区分配导出符号。
pub const ALLOC: &str = "atp_alloc";
/// 插件缓冲区回收导出符号。
pub const FREE: &str = "atp_free";
/// 插件操作调度导出符号。
pub const CALL: &str = "atp_call";
/// 单条请求或响应最多使用的 UTF-8 字节数。
pub const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
/// 每次诊断日志导入最多读取的 UTF-8 字节数。
pub const MAX_LOG_BYTES: usize = 1024;
/// 可选操作未实现时使用的错误码。
pub const UNSUPPORTED_OP: &str = "unsupported_op";

/// 操作编号由 engine_api_version 的主版本固定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum OpCode {
    /// 初始化状态并分配身份。
    InitGame = 1,
    /// 投影指定查看者可见的内容。
    ProjectView = 2,
    /// 校验玩家动作。
    ValidateAction = 3,
    /// 执行玩家动作。
    ApplyAction = 4,
    /// 判定胜负。
    CheckVictory = 5,
    /// 查询可选的确定性兜底动作。
    GetFallbackAction = 6,
    /// 查询可选的主持人工具声明。
    GetGmTools = 7,
    /// 只读查询玩家可见的领域资源。
    QueryAgentContext = 8,
    /// 基于本步已裁剪的可见事件生成可选桌面演出脚本。
    ProjectPresentation = 9,
}

impl TryFrom<i32> for OpCode {
    type Error = AbiError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::InitGame),
            2 => Ok(Self::ProjectView),
            3 => Ok(Self::ValidateAction),
            4 => Ok(Self::ApplyAction),
            5 => Ok(Self::CheckVictory),
            6 => Ok(Self::GetFallbackAction),
            7 => Ok(Self::GetGmTools),
            8 => Ok(Self::QueryAgentContext),
            9 => Ok(Self::ProjectPresentation),
            _ => Err(AbiError::new(UNSUPPORTED_OP, "未知操作编号")),
        }
    }
}

/// 插件操作的失败原因，详情仅供宿主诊断。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbiError {
    /// 可供宿主判定失败类别的稳定错误码。
    pub code: String,
    /// 供插件开发者排查的错误信息。
    pub message: String,
}

impl AbiError {
    /// 构造包含错误码和诊断信息的失败响应。
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// 统一响应信封；成功的可空结果仍通过 `value` 字段传输。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AbiResponse<T> {
    /// 操作执行成功。
    Ok { value: T },
    /// 操作无法执行。
    Error { code: String, message: String },
}

impl<T> From<Result<T, AbiError>> for AbiResponse<T> {
    fn from(result: Result<T, AbiError>) -> Self {
        match result {
            Ok(value) => Self::Ok { value },
            Err(AbiError { code, message }) => Self::Error { code, message },
        }
    }
}

/// 权威阶段配置，与引擎序列化格式一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Phase {
    pub name: String,
    pub round_num: u32,
    pub floor_mode: FloorMode,
    pub active_speaker_id: Option<String>,
}

/// 引擎据此裁剪规则事件的当前席位身份。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerIdentity {
    pub role_id: Option<String>,
    pub team_id: Option<String>,
}

/// 引擎替插件持有的完整规则状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginState {
    pub data: Value,
    pub phase: Phase,
    pub identities: BTreeMap<String, PlayerIdentity>,
}

/// 插件开局需要的席位信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomPlayer {
    pub id: String,
    /// 房间内唯一的座号，从 1 开始。
    pub seat_no: u32,
    pub player_type: PlayerType,
    pub display_name: String,
}

/// 与引擎持久化分类一致的席位类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayerType {
    /// 本机人类席位。
    LocalHuman,
    /// 远程人类席位。
    RemoteHuman,
    /// AI 玩家席位。
    Ai,
    /// 非玩家角色席位。
    Npc,
    /// 非参战的主持人席位。
    Gm,
}

/// 房间授予的查看权限。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewerAccess {
    /// 当前参战玩家。
    Player,
    /// 可接收主持人事件的查看者。
    GameMaster,
    /// 只可接收公共内容的查看者。
    Spectator,
    /// 经房间授权接收主持人内容的观战者。
    AuthorizedSpectator,
    /// 经房间授权查看终局复盘的查看者。
    AuthorizedReplay,
}

/// 查看者身份与房间授予的权限。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewerContext {
    pub viewer_id: String,
    pub role_id: Option<String>,
    pub team_id: Option<String>,
    pub access: ViewerAccess,
}

/// 待提交的可见范围事件，由引擎分配序号与时间戳。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewEvent<V = VisibilityScope> {
    pub event_type: String,
    pub actor_id: Option<String>,
    pub payload: Value,
    pub visibility: V,
}

/// 初始化对局的 ABI 请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitGameInput<I = String, C = Value, P = Vec<RoomPlayer>> {
    pub room_id: I,
    pub config: C,
    pub players: P,
    pub rng_seed: u64,
}

/// 初始化后需要原子提交的状态与事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitGameOutput<S = PluginState, E = NewEvent> {
    pub state: S,
    pub events: Vec<E>,
}

/// 为指定查看者生成视图的请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectViewInput<S = PluginState, V = ViewerContext> {
    pub state: S,
    pub viewer: V,
}

/// 校验动作的请求，状态字段只包含规则自有数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidateActionInput<S = Value, I = String, A = GameAction> {
    pub state: S,
    pub actor_id: I,
    pub action: A,
}

/// 执行动作的请求，状态字段包含权威阶段与身份。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyActionInput<S = PluginState, I = String, A = GameAction> {
    pub state: S,
    pub actor_id: I,
    pub action: A,
}

/// 执行动作后需要原子提交的状态、事件和阶段重入标记。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyActionOutput<S = PluginState, E = NewEvent> {
    pub state: S,
    pub events: Vec<E>,
    pub reenter_phase: bool,
}

/// 判定胜负的请求，状态字段只包含规则自有数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckVictoryInput<S = Value> {
    pub state: S,
}

/// 查询给定席位兜底动作的请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FallbackActionInput<S = PluginState, I = String> {
    pub state: S,
    pub actor_id: I,
}

/// 查询所用状态和身份由宿主绑定，禁止从模型参数读取。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryAgentContextInput<S = PluginState, V = ViewerContext, Q = AgentQuery> {
    pub state: S,
    pub viewer: V,
    pub query: Q,
}

/// 玩家获授权的只读资源请求。能力探测仅由宿主发起。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentQuery {
    /// 只返回资源类别，不披露对象或数量。
    Describe,
    /// 列出本席目录，先裁剪再分页。
    List {
        resource: String,
        cursor: Option<String>,
        #[serde(default = "page_size")]
        limit: u16,
    },
    /// 重新验证目录项权限后返回正文分块。
    Get {
        resource: String,
        id: String,
        cursor: Option<String>,
        #[serde(default = "page_size")]
        limit: u16,
    },
}

fn page_size() -> u16 {
    6
}

/// 资源类别，不得包含剧情实例或隐藏总数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceDescriptor {
    pub key: String,
    pub label: String,
    pub description: String,
}

/// 按稳定标识排序的可见目录项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceSummary {
    pub id: String,
    pub title: String,
    pub summary: String,
}

/// 指定目录项的一段正文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceChunk {
    pub id: String,
    pub title: String,
    pub content: String,
}

/// 单次查询的裁剪结果。无权与未知对象均返回空页。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentQueryResult {
    /// 当前授权下可描述的资源类别。
    Description { resources: Vec<ResourceDescriptor> },
    /// 本席可见的对象摘要。
    List {
        items: Vec<ResourceSummary>,
        next: Option<String>,
    },
    /// 同一对象的有序正文块。
    Detail {
        items: Vec<ResourceChunk>,
        next: Option<String>,
    },
}

/// 基于本步已裁剪可见事件生成增量演出脚本的请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectPresentationInput<S = PluginState, V = ViewerContext, E = Vec<GameEvent>> {
    pub state: S,
    pub viewer: V,
    pub step_events: E,
}

/// 查询主持人工具的空对象请求。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetGmToolsInput {}

/// 主持人工具的声明，鉴权与执行由宿主负责。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolSpec {
    /// 工具的稳定名称。
    pub name: String,
    /// 供模型选择工具时参考的说明。
    pub description: String,
    /// 校验调用参数的 JSON Schema。
    pub parameters_schema: Value,
}

/// 把响应指针放在高 32 位，字节数放在低 32 位。
pub const fn pack_buffer(ptr: u32, len: u32) -> u64 {
    ((ptr as u64) << 32) | len as u64
}

/// 解码响应指针和字节数，调用方仍需校验内存范围。
pub const fn unpack_buffer(buffer: u64) -> (u32, u32) {
    ((buffer >> 32) as u32, buffer as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_abi_rejects_unassigned_codes_and_authority_fields() {
        assert_eq!(OpCode::try_from(10).unwrap_err().code, UNSUPPORTED_OP);
        assert_eq!(OpCode::try_from(9), Ok(OpCode::ProjectPresentation));
        assert_eq!(OpCode::try_from(8), Ok(OpCode::QueryAgentContext));
        assert!(
            serde_json::from_str::<AgentQuery>(r#"{"op":"list","resource":"a","viewer":"gm"}"#)
                .is_err()
        );
    }
}
