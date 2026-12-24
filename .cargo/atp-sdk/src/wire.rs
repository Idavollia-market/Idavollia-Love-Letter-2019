//! 与共享协议兼容的规则数据
//!
//! 职责：
//!   1. 为无标准库的插件提供对局数据与界面指令的 JSON 表示。
//!
//! 约束：
//!   - 载荷字段与共享协议的序列化契约一致，宿主直接使用协议类型收发。

use crate::layout::LayoutNode;
use alloc::{collections::BTreeMap, string::String, vec::Vec};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 指定引擎事件或受保护字段可见的对象范围。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum VisibilityScope {
    /// 向所有有权接收房间公共状态的查看者公开。
    Public,
    /// 只向指定玩家标识公开。
    Players { targets: Vec<String> },
    /// 只向当前持有指定角色的玩家公开。
    Roles { targets: Vec<String> },
    /// 只向指定阵营的成员公开。
    Teams { targets: Vec<String> },
    /// 仅向具备主持人权限的查看者公开。
    GmOnly,
}

/// 记录已提交的对局事件、生成时间和可见范围；传入演出投影前已按查看者裁剪。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameEvent {
    pub seq: u64,
    pub event_type: String,
    pub actor_id: Option<String>,
    pub payload: Value,
    pub visibility: VisibilityScope,
    pub created_at_ms: i64,
}

/// 表示玩家提交的标准动作，携带动作数据和可选的请求标识与预期阶段序号。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameAction {
    pub action_type: String,
    pub payload: Value,
    pub client_req_id: Option<String>,
    pub expected_phase_seq: Option<u64>,
}

/// 表示引擎对动作的校验结果，并为非法动作返回可用于纠错的信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ValidationResult {
    /// 动作通过规则校验。
    Valid,
    /// 动作未通过校验，包含错误码、说明和可选的纠错提示。
    Invalid {
        code: String,
        message: String,
        hint: Option<String>,
    },
}

/// 记录获胜阵营、获胜玩家和本局结束的原因与摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VictoryResult {
    pub winning_teams: Vec<String>,
    pub winner_ids: Vec<String>,
    pub reason: String,
    pub summary: String,
}

/// 描述对局阶段内如何收集动作或分配发言权。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FloorMode {
    /// 按顺序逐一授予发言或行动机会。
    Sequential,
    /// 在同一阶段收集多名玩家的动作后结算。
    Concurrent,
    /// 允许有权限的玩家在阶段开放时主动交互。
    OpenFloor,
    /// 按发言竞价结果分配话筒。
    Bidding,
}

/// 描述当前查看者可以提交的动作，并提供供客户端构造载荷的 Schema。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowedAction {
    pub action_type: String,
    pub label: String,
    pub payload_schema: Value,
}

/// 描述投影视图中可见的玩家席位标识、顺序和显示名称。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerSeatView {
    pub actor_id: String,
    /// 房间内用于显示的座号，从 1 开始。
    pub seat_no: u32,
    pub display_name: String,
}

/// 提供权威引擎为单个查看者裁剪后的公共与私有状态、可用动作和界面指令。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectedView {
    pub room_id: String,
    pub viewer_id: String,
    pub phase: String,
    pub phase_seq: u64,
    pub round_num: u32,
    pub floor_mode: FloorMode,
    pub active_speaker_id: Option<String>,
    pub players: Vec<PlayerSeatView>,
    /// 公开状态。当前阶段或局面摘要写入 `summary` 字符串，供实时舞台和复盘共用。
    pub public_state: Value,
    pub private_state: Value,
    pub allowed_actions: Vec<AllowedAction>,
    pub ui_directives: Vec<UiDirective>,
}

/// 投影中的舞台入口和宿主工具。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "component", rename_all = "snake_case", deny_unknown_fields)]
pub enum UiDirective {
    /// 当前视角唯一的可选舞台。
    Layout { root: LayoutNode },
    /// 集中展示仅当前查看者可见的条目，并可要求按住查看。
    SecretDrawer {
        entries: Vec<SecretEntry>,
        press_to_reveal: bool,
    },
    /// 打开一份由插件撰写的规则说明。客户端只排版，不写具体游戏规则。
    RulesGuide {
        title: String,
        sections: Vec<GuideSection>,
    },
}

/// 舞台叶子，只包含允许在布局中排列的展示组件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    remote = "Self",
    tag = "component",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum StageComponent {
    /// 挂载插件清单声明的包内面板。
    SandboxPanel,
    /// 挂载具名入口，在线格式沿用 sandbox_panel。
    #[serde(rename(serialize = "sandbox_panel", deserialize = "named_sandbox_panel"))]
    NamedSandboxPanel { panel_id: String },
    /// 显示当前阶段的头图、轮次和公开摘要。
    PhaseHero,
    /// 以列表显示公开席位和当前动作的目标选择状态。
    SeatList,
    /// 排列当前查看者获准接收的线索卡。
    ClueCardGrid { cards: Vec<ClueCard> },
    /// 显示插件在公开 UI 资源索引中声明的图片。
    ImagePanel {
        asset_id: String,
        alt: String,
        caption: Option<String>,
    },
    /// 显示角色属性、数值条、物品和检定入口。
    CharacterSheet {
        name: String,
        attributes: BTreeMap<String, Value>,
        meters: Vec<CharacterMeter>,
        inventory: Vec<String>,
        checks: Vec<GameAction>,
    },
    /// 按椭圆牌桌摆放席位、公共牌区、牌堆和查看者手牌。
    ///
    /// 客户端只排版，并把点选写进动作字段，不解释具体游戏规则。
    TableScene {
        seats: Vec<TableSeat>,
        zones: Vec<TableZone>,
        actions: Vec<TableAction>,
    },
}

impl Serialize for StageComponent {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for StageComponent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut value = Value::deserialize(deserializer)?;
        if value["component"] == "sandbox_panel" {
            if value.get("replaces_table").is_some() {
                return Err(serde::de::Error::custom(
                    "sandbox_panel 不支持 replaces_table，请删除该字段，按需下发 table_scene",
                ));
            }
            if !value["panel_id"].is_null() {
                value["component"] = Value::String("named_sandbox_panel".into());
            }
        }
        Self::deserialize(value).map_err(serde::de::Error::custom)
    }
}

/// 描述一张可见线索卡，并在允许公开时提供分享动作。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClueCard {
    pub id: String,
    pub title: String,
    pub content: String,
    pub highlighted: bool,
    pub share_action: Option<GameAction>,
}

/// 提供角色面板绘制进度条所需的当前值和上限。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterMeter {
    pub label: String,
    pub current: i32,
    pub max: u32,
}

/// 承载已获准向当前查看者展示的一条私密信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretEntry {
    pub label: String,
    pub content: String,
    /// 条目揭示时可展示的插件图片标识，对应公开素材索引中的图片。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<String>,
}

/// 牌桌上的一个席位及其获准展示的状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableSeat {
    pub actor_id: String,
    /// 席位计分短句，如「2/7」。
    pub status: String,
    /// 由插件声明文案和色调的席位标记。
    pub badges: Vec<TableBadge>,
    /// 为真时席位降低强调，通常表示已不能继续行动。
    pub dimmed: bool,
    /// 面向其他玩家的牌背数量。
    pub concealed: u32,
    /// 牌背图片键。没有牌背时为空。
    pub back_asset: Option<String>,
    /// 计分图标的公开图片键。
    pub token_asset: Option<String>,
    /// 已获准摊在该席位前的牌面。
    pub shown: Vec<TableCard>,
    /// 挂载在该席位上的棋子或指示物。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<Vec<TableToken>>,
}

/// 席位徽章的文案与视觉语义。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableBadge {
    pub label: String,
    pub tone: BadgeTone,
}

/// 客户端席位徽章使用的语义配色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BadgeTone {
    /// 普通状态。
    Neutral,
    /// 需要注意的标记。
    Accent,
    /// 获胜、受保护等正向状态。
    Success,
    /// 出局、受惩罚等负向状态。
    Danger,
}

/// 牌桌上的一块区域：手牌、桌心、牌堆、候选项或参考图。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableZone {
    pub id: String,
    pub slot: TableSlot,
    pub label: String,
    /// 牌堆张数。为空时按卡片张数显示。
    pub count: Option<u32>,
    pub cards: Vec<TableCard>,
    /// 挂载在该区域上的棋子或指示物。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<Vec<TableToken>>,
}

/// 牌桌区域在椭圆桌上的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableSlot {
    /// 查看者面前的手牌。
    Hand,
    /// 桌心公开牌。
    Center,
    /// 可叠放的牌堆，最后一张在最上。
    Pile,
    /// 补齐动作字段的候选项。
    Choices,
    /// 可打开放大的公开参考图。
    Reference,
}

/// 牌桌上的一张牌或一张可点选的图片。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableCard {
    /// 跨帧追踪同一张牌的稳定实例标识；暗置或不可追踪时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    pub asset_id: String,
    pub alt: String,
    pub caption: Option<String>,
    /// 牌面的规则短句，空值表示无说明。
    #[serde(default)]
    pub detail: Option<String>,
    /// 缺省时使用悬浮提示（`tooltip`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_placement: Option<TableCardDetailPlacement>,
    pub face_down: bool,
    /// 候选项的业务值，只能包含当前视角有权读取的数据。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

/// 牌桌席位或区域上的通用棋子或指示物。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableToken {
    /// 跨帧追踪同一枚棋子的稳定实例标识；不可追踪时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    /// 公开素材索引中的棋子或指示物图片键。
    pub asset_id: String,
    /// 简短可读标签。
    pub label: String,
    /// 堆叠数量；单件时可省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

/// 声明牌面规则文案相对于卡图的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableCardDetailPlacement {
    /// 鼠标悬停后在牌面旁显示提示。
    Tooltip,
    /// 将原生说明叠印在卡图预留的文字框内。
    Overlay,
    /// 卡图已有印刷文字时，将原生说明显示在图下。
    Below,
}

/// 规则说明中的一节。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuideSection {
    pub heading: String,
    pub paragraphs: Vec<String>,
}

/// 单个可用动作在牌桌上的输入来源。字段顺序只用于消解同一来源的歧义。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableAction {
    pub action_type: String,
    pub bindings: Vec<TableBinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_order: Option<Vec<String>>,
}

/// 一次操作原子地填写多个参数。空映射仅选择动作。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableBinding {
    pub source: TableSource,
    pub assign: BTreeMap<String, TableAssignment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ordered: Option<bool>,
}

/// 只匹配当前视角可见的对象。区域和席位限定对象所属的位置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TableSource {
    /// 可见卡牌。
    Card {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        zone: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        seat: Option<String>,
    },
    /// 玩家席位。
    Seat {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// 桌面区域。
    Zone {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// 棋子或指示物。
    Token {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        zone: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        seat: Option<String>,
    },
    /// 区域中带业务值的候选项。
    Choice {
        zone: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// 行动区输入。
    Form,
}

/// 字段来自对象、控件或固定的 JSON 值。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum TableAssignment {
    /// 从本次操作读取值。
    From { from: TableInputValue },
    /// 固定值，保留原始 JSON 类型。
    Const {
        #[serde(rename = "const")]
        value: Value,
    },
}

/// 本次输入允许读取的内容。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableInputValue {
    /// 牌或棋子的实例标识、席位或区域标识。
    ObjectId,
    /// 候选项或控件的值。
    Value,
}

impl TableAction {
    /// 将一组交互来源关联到同名的可用动作。
    pub fn new(kind: &str, bindings: Vec<TableBinding>) -> Self {
        Self {
            action_type: kind.into(),
            bindings,
            field_order: None,
        }
    }
}

impl TableBinding {
    /// 只选定动作，不向载荷添加额外字段。
    pub fn new(source: TableSource) -> Self {
        Self {
            source,
            assign: BTreeMap::new(),
            label: None,
            hint: None,
            ordered: None,
        }
    }
    /// 从同一次输入中写入一个参数。
    pub fn with(mut self, field: &str, value: TableInputValue) -> Self {
        self.assign
            .insert(field.into(), TableAssignment::From { from: value });
        self
    }
    /// 用区域内的卡牌实例标识填写参数。
    pub fn cards(zone: &str, field: &str) -> Self {
        Self::new(TableSource::Card {
            zone: Some(zone.into()),
            seat: None,
            id: None,
        })
        .with(field, TableInputValue::ObjectId)
    }
    /// 用候选牌携带的业务值填写参数。
    pub fn choices(zone: &str, field: &str) -> Self {
        Self::new(TableSource::Choice {
            zone: zone.into(),
            id: None,
        })
        .with(field, TableInputValue::Value)
    }
    /// 用玩家标识填写目标。
    pub fn seats(field: &str) -> Self {
        Self::new(TableSource::Seat { id: None }).with(field, TableInputValue::ObjectId)
    }
    /// 选定固定区域对应的用途。
    pub fn zone(zone: &str, label: &str) -> Self {
        Self {
            label: Some(label.into()),
            ..Self::new(TableSource::Zone {
                id: Some(zone.into()),
            })
        }
    }
}

/// 牌桌演出使用的统一空间锚点，解耦具体组件排版。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BoardAnchor {
    /// 牌桌区域。
    Zone { id: String },
    /// 玩家席位。
    Seat { actor_id: String },
    /// 牌堆。
    Pile { id: String },
    /// 终局已存在的卡牌或棋子实体。
    Instance { id: String },
    /// 数值条、抽屉或属性槽位。
    Slot { id: String },
    /// 沙盒面板或异构棋盘的自定义逻辑锚点。
    Custom { id: String },
}

/// 演出批次的时间轴调度模式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresentationMode {
    /// 常规快播，新帧到来或玩家交互即抢占收束至终局。
    #[default]
    Immediate,
    /// 可跳过分拍解说队列，逐拍展示配图、标题与动作。
    Queue,
}

/// 正交桌面演出动词，不绑定单款桌游的具体规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionKind {
    /// 从牌堆抽牌或发牌。
    Draw,
    /// 在锚点之间移动卡牌、棋子或物体。
    Move,
    /// 翻转卡牌或指示物正反面。
    Flip,
    /// 在目标锚点生成新物体。
    Spawn,
    /// 物体退场、销毁或进入视野雾区边界。
    Despawn,
    /// 牌堆或容器洗牌抖动。
    Shuffle,
    /// 按指定下标插入牌堆或序列。
    Insert,
    /// 两处实体或手牌互换位置。
    Swap,
    /// 多方物体集中收拢到目标锚点。
    Gather,
    /// 从堆叠容器拆出一件或多件物体。
    Split,
    /// 横置、竖直或旋转物体朝向。
    Orient,
    /// 席位或区域标记出现与变更。
    Badge,
    /// 席位出局弱化或淘汰反馈。
    Eliminate,
    /// 发言焦点沿桌沿移动。
    Speaker,
    /// 对席位、区域或实体进行短促强调。
    Highlight,
    /// 骰子或硬币定格至引擎已决定的结果。
    Roll,
    /// 资源、分数或数值条滚动变化。
    Count,
    /// 在锚点上方弹出数值或状态短句浮字。
    Float,
    /// 短暂窥视（授权视角见明面，旁观视角仅见牌背抬起）。
    Peek,
    /// 私密线索、身份或物品投递至私人区域。
    Deliver,
    /// 昼夜、幕次或阶段交叉淡变。
    Phase,
    /// 舞台焦点短暂聚焦关键席位或区域。
    Focus,
}

/// 单条演出指令所作用的视觉主体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MotionSubject {
    /// 终局可追踪的实体实例，可选附带当前视角允许展示的贴图键。
    Instance {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asset_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// 仅按公开资源贴图键展示的匿名物体。
    Asset {
        asset_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// 从堆叠拆出的匿名件，可选标注数量与贴图键。
    StackItem {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asset_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<u32>,
    },
}

/// 卡牌在演出目标时刻的朝向状态，须已按当前查看者视角裁剪。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardFace {
    /// 牌背朝上。
    Down,
    /// 牌面朝上。
    Up,
    /// 保持原有朝向不变。
    Unchanged,
}

/// 单次增量提交对应的权威演出脚本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Presentation {
    /// 同一批次稳定标识（如 `"{seq}"`），客户端据此去重避免重复播放。
    pub batch_id: String,
    /// 调度模式：常规快播或可跳过分拍队列。
    #[serde(default)]
    pub mode: PresentationMode,
    /// 按拍序编排的演出指令。
    pub cues: Vec<MotionCue>,
}

/// 单条正交演出原语指令。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MotionCue {
    /// 同一数字并行播放；数字递增则等待上一拍结束后推进。
    #[serde(default)]
    pub group: u16,
    /// 抽象桌游视觉动词。
    pub kind: MotionKind,
    /// 主体：实例 ID、资源贴图键或从堆叠拆出的匿名件。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<MotionSubject>,
    /// 起始锚点。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<BoardAnchor>,
    /// 目标锚点。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<BoardAnchor>,
    /// 棋子或物体移动的可选途经锚点（仅限查看者可见路径）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub via: Vec<BoardAnchor>,
    /// 目标牌面状态，须已是查看者可见的一面。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<CardFace>,
    /// 数值滚动的起始值。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count_from: Option<i64>,
    /// 数值滚动的目标值。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count_to: Option<i64>,
    /// 插入位置下标等可选序号参数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
    /// 横置或旋转的目标角度（度）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle: Option<i32>,
    /// 骰面、硬币面或短句浮字（已按视角裁剪）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// 队列模式下配套展示的卡图素材键。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_asset: Option<String>,
    /// 队列或转场模式下展示的短标题。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 队列模式下配套展示的说明文本。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// 窥视或队列停留基线（毫秒），客户端按倍速与安全上限缩放。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_ms: Option<u32>,
}
