//! 2019 版《情书》权威对局状态
//!
//! 职责：
//!   1. 维护牌库顺序、暗置牌、各席手牌、侍女保护、弃牌记录、间谍计数与钟情标记。
//!   2. 负责每轮洗牌发牌、公开摘要拼装及终局胜负判定。
//!
//! 约束：
//!   - 暗置牌、剩余牌库与其他席位的手牌编号只能留在这份权威状态里，不得进入公开投影。

use alloc::{
    collections::{BTreeMap, BTreeSet},
    format,
    string::String,
    vec,
    vec::Vec,
};
use plugin_sdk::{PluginRng, abi::*};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::cards::{Card, Role, build_deck};

/// 从出牌到终局的权威阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Stage {
    Play,
    Chancellor,
    RoundResult,
    MatchOver,
}

impl Stage {
    /// 返回与 `ui_schema.json` 中 `phase_labels` 一致的阶段标识。
    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Chancellor => "chancellor",
            Self::RoundResult => "round_result",
            Self::MatchOver => "match_over",
        }
    }

    /// 情书所有行动阶段均按单席轮流推进。
    pub(super) const fn floor(self) -> FloorMode {
        FloorMode::Sequential
    }
}

/// 一张公开进入弃牌堆的牌及其产生原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum DiscardReason {
    Played,
    PrinceDiscard,
    EliminatedReveal,
}

impl DiscardReason {
    /// 返回线索卡片展示的中文原因标签。
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Played => "主动打出",
            Self::PrinceDiscard => "王子弃牌",
            Self::EliminatedReveal => "出局亮牌",
        }
    }
}

/// 一条公开弃牌记录，仅记录公开角色与事实，不含私密牌实例编号。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct DiscardRecord {
    pub(super) seq: u32,
    pub(super) actor_id: String,
    pub(super) role: Role,
    pub(super) reason: DiscardReason,
    pub(super) detail: String,
}

/// 桌面上「刚打出」那一张的公开锚点，不是手牌私有编号。
pub(super) const LAST_PLAYED_ANCHOR: &str = "last-played";

/// 弃牌堆顶面的公开锚点。
pub(super) const DISCARD_TOP_ANCHOR: &str = "discard-top";

/// 最近一次公开打出的牌，供全桌牌心展示。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct LastPlayed {
    pub(super) actor_id: String,
    pub(super) role: Role,
    pub(super) caption: String,
}

/// 祭祀查验得到的私密记录，仅对查验者本人可见。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct PriestPeek {
    pub(super) round_num: u32,
    pub(super) turn_num: u32,
    pub(super) target_id: String,
    pub(super) role: Role,
}

/// 本轮结算时参与亮牌比点的公开条目。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ShowdownEntry {
    pub(super) actor_id: String,
    pub(super) role: Role,
}

/// 本轮结束时的公开结算记录。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct RoundOutcome {
    pub(super) round_num: u32,
    pub(super) reason: String,
    pub(super) round_winners: Vec<String>,
    pub(super) spy_winner: Option<String>,
    pub(super) showdown: Vec<ShowdownEntry>,
    pub(super) summary: String,
}

/// 由宿主持久化并原样传回的完整规则状态。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Board {
    pub(super) room_id: String,
    pub(super) seats: Vec<PlayerSeatView>,
    pub(super) target_tokens: u32,
    pub(super) tokens: BTreeMap<String, u32>,
    pub(super) round: u32,
    pub(super) turn: u32,
    pub(super) stage: Stage,
    pub(super) active_player: String,
    /// 牌库按「顶到底」存放：索引 0 为下一张抽出的牌，末尾为牌库底。
    pub(super) deck: Vec<Card>,
    /// 本轮暗置的一张牌，仅在必须抽牌且牌库已空时交给该玩家。
    pub(super) set_aside: Option<Card>,
    pub(super) hands: BTreeMap<String, Vec<Card>>,
    pub(super) alive: BTreeSet<String>,
    pub(super) protected: BTreeSet<String>,
    pub(super) spy_played: BTreeSet<String>,
    pub(super) discards: Vec<DiscardRecord>,
    pub(super) priest_peeks: BTreeMap<String, Vec<PriestPeek>>,
    pub(super) last_played: Option<LastPlayed>,
    pub(super) last_public_note: String,
    pub(super) round_outcome: Option<RoundOutcome>,
    pub(super) next_starter: Option<String>,
}

impl Board {
    /// 按 2019 版规则返回不同人数对应的获胜钟情标记数。
    pub(super) const fn target_tokens_for(players: usize) -> u32 {
        match players {
            2 => 6,
            3 => 5,
            4 => 4,
            _ => 3,
        }
    }

    /// 创建整场对局并立即洗牌、暗置、发牌并启动第 1 轮。
    pub(super) fn open(
        room_id: String,
        seats: Vec<PlayerSeatView>,
        rng: &mut impl PluginRng,
        events: &mut Vec<NewEvent>,
    ) -> Result<Self, AbiError> {
        let target_tokens = Self::target_tokens_for(seats.len());
        let tokens = seats
            .iter()
            .map(|seat| (seat.actor_id.clone(), 0))
            .collect();
        let mut board = Self {
            room_id,
            seats,
            target_tokens,
            tokens,
            round: 1,
            turn: 0,
            stage: Stage::Play,
            active_player: String::new(),
            deck: Vec::new(),
            set_aside: None,
            hands: BTreeMap::new(),
            alive: BTreeSet::new(),
            protected: BTreeSet::new(),
            spy_played: BTreeSet::new(),
            discards: Vec::new(),
            priest_peeks: BTreeMap::new(),
            last_played: None,
            last_public_note: String::new(),
            round_outcome: None,
            next_starter: None,
        };
        board.start_round(None, rng, events)?;
        Ok(board)
    }

    /// 从 ABI 载荷解码对局状态。
    pub(super) fn decode(data: Value) -> Result<Self, AbiError> {
        serde_json::from_value(data)
            .map_err(|_| AbiError::new("invalid_state", "无法读取情书对局状态"))
    }

    /// 编码将交给宿主持久化的对局状态。
    pub(super) fn encode(&self) -> Result<Value, AbiError> {
        serde_json::to_value(self)
            .map_err(|_| AbiError::new("invalid_state", "无法编码情书对局状态"))
    }

    /// 开始一轮：洗牌、暗置 1 张、每人发 1 张，再由先手抽 1 张进入出牌阶段。
    pub(super) fn start_round(
        &mut self,
        starter: Option<&str>,
        rng: &mut impl PluginRng,
        events: &mut Vec<NewEvent>,
    ) -> Result<(), AbiError> {
        let mut deck = build_deck(self.round);
        rng.shuffle(&mut deck);
        let starter_id = match starter {
            Some(id) if self.has_seat(id) => id.into(),
            _ => {
                let index = rng.gen_range_usize(0..self.seats.len());
                self.seats[index].actor_id.clone()
            }
        };

        let set_aside = deck
            .first()
            .cloned()
            .ok_or_else(|| AbiError::new("invalid_state", "牌库为空，无法暗置底牌"))?;
        deck.remove(0);

        self.turn = 1;
        self.stage = Stage::Play;
        self.active_player = starter_id.clone();
        self.set_aside = Some(set_aside);
        self.hands.clear();
        self.alive.clear();
        self.protected.clear();
        self.spy_played.clear();
        self.discards.clear();
        self.priest_peeks.clear();
        self.last_played = None;
        self.round_outcome = None;
        self.next_starter = None;

        for seat in &self.seats {
            self.alive.insert(seat.actor_id.clone());
            self.hands
                .insert(seat.actor_id.clone(), Vec::with_capacity(3));
        }

        events.push(event(
            "round_started",
            None,
            json!({
                "round_num": self.round,
                "starter_id": starter_id,
                "summary": format!("第 {} 轮开始，{}先手。集齐 {} 枚钟情标记获胜。", self.round, self.seat_name(&starter_id), self.target_tokens),
                "target_tokens": self.target_tokens,
            }),
            VisibilityScope::Public,
        ));

        for seat in &self.seats {
            let card = deck.remove(0);
            events.push(event(
                "card_dealt",
                Some(&seat.actor_id),
                json!({
                    "round_num": self.round,
                    "card_id": card.id,
                    "rank": card.role.rank(),
                }),
                personal(&seat.actor_id),
            ));
            self.hands
                .get_mut(&seat.actor_id)
                .expect("所有席位均已初始化手牌")
                .push(card);
        }

        // 先手立即抽 1 张进入自己的出牌回合。
        let first_draw = deck.remove(0);
        events.push(event(
            "card_drawn",
            Some(&starter_id),
            json!({
                "round_num": self.round,
                "card_id": first_draw.id,
                "rank": first_draw.role.rank(),
                "from_set_aside": false,
            }),
            personal(&starter_id),
        ));
        self.hands
            .get_mut(&starter_id)
            .expect("先手必在参战席位中")
            .push(first_draw);
        self.deck = deck;

        let starter_name = self.seat_name(&starter_id);
        self.last_public_note = format!("第 {} 轮开始，轮到{}出牌", self.round, starter_name);
        Ok(())
    }

    /// 判断标识是否属于当前房间的参战席位。
    pub(super) fn has_seat(&self, actor_id: &str) -> bool {
        self.seats.iter().any(|seat| seat.actor_id == actor_id)
    }

    /// 返回席位展示名，未知时回退为标识。
    pub(super) fn seat_name<'a>(&'a self, actor_id: &'a str) -> &'a str {
        self.seats
            .iter()
            .find(|seat| seat.actor_id == actor_id)
            .map_or(actor_id, |seat| seat.display_name.as_str())
    }

    /// 按座次顺序列出本轮尚未出局的席位。
    pub(super) fn living(&self) -> impl Iterator<Item = &str> {
        self.seats
            .iter()
            .map(|seat| seat.actor_id.as_str())
            .filter(|id| self.alive.contains(*id))
    }

    /// 从当前席位的下一顺位开始，按顺时针返回其余存活席位。
    pub(super) fn clockwise_other_living(&self, actor: &str) -> Vec<&str> {
        let Some(pos) = self.seats.iter().position(|seat| seat.actor_id == actor) else {
            return Vec::new();
        };
        let len = self.seats.len();
        (1..len)
            .map(|offset| self.seats[(pos + offset) % len].actor_id.as_str())
            .filter(|id| self.alive.contains(*id))
            .collect()
    }

    /// 返回按顺时针排列的其余未受侍女保护存活席位。
    pub(super) fn other_targets(&self, actor: &str) -> Vec<&str> {
        self.clockwise_other_living(actor)
            .into_iter()
            .filter(|id| !self.protected.contains(*id))
            .collect()
    }

    /// 返回王子可选目标（顺时针其他未受保护席位优先，最后附带自己）。
    pub(super) fn prince_targets(&self, actor: &str) -> Vec<&str> {
        let mut targets = self.other_targets(actor);
        if let Some(seat) = self
            .seats
            .iter()
            .find(|seat| seat.actor_id == actor)
            .filter(|seat| {
                self.alive.contains(&seat.actor_id) && !self.protected.contains(&seat.actor_id)
            })
        {
            targets.push(seat.actor_id.as_str());
        }
        targets
    }

    /// 检查指定席位手牌是否触发女伯爵强制打出约束。
    pub(super) fn countess_forced(&self, actor: &str) -> bool {
        let Some(hand) = self.hands.get(actor) else {
            return false;
        };
        let has_countess = hand.iter().any(|card| card.role == Role::Countess);
        let has_royal = hand
            .iter()
            .any(|card| matches!(card.role, Role::King | Role::Prince));
        has_countess && has_royal
    }

    /// 返回当前是否轮到指定席位提交动作。
    pub(super) fn can_actor_act(&self, actor: &str) -> bool {
        self.stage != Stage::MatchOver && self.active_player == actor
    }

    /// 返回当前阶段持麦席位；终局不再指定活跃席位。
    pub(super) fn active_speaker(&self) -> Option<String> {
        (self.stage != Stage::MatchOver).then(|| self.active_player.clone())
    }

    /// 生成供房间调度使用的阶段信息。
    pub(super) fn phase(&self) -> Phase {
        Phase {
            name: self.stage.id().into(),
            round_num: self.round,
            floor_mode: self.stage.floor(),
            active_speaker_id: self.active_speaker(),
        }
    }

    /// 用一句话概括最近一次公开结果或终局胜负，避免复述结构化分数字段。
    pub(super) fn summary_sentence(&self) -> String {
        if self.stage == Stage::MatchOver
            && let Some(victory) = self.victory()
        {
            return victory.summary;
        }
        self.last_public_note.clone()
    }

    /// 检查是否有玩家率先达到目标钟情标记数。
    pub(super) fn victory(&self) -> Option<VictoryResult> {
        let winners: Vec<String> = self
            .seats
            .iter()
            .filter(|seat| {
                self.tokens.get(&seat.actor_id).copied().unwrap_or(0) >= self.target_tokens
            })
            .map(|seat| seat.actor_id.clone())
            .collect();
        if winners.is_empty() {
            return None;
        }
        let names: Vec<_> = winners.iter().map(|id| self.seat_name(id)).collect();
        let summary = format!(
            "{}率先集齐 {} 枚钟情标记，赢得整场《情书》对局！",
            names.join("、"),
            self.target_tokens
        );
        Some(VictoryResult {
            winning_teams: Vec::new(),
            winner_ids: winners,
            reason: "affection".into(),
            summary,
        })
    }
}

/// 构造由宿主按指定范围投递的事件。
pub(super) fn event(
    kind: &str,
    actor: Option<&str>,
    payload: Value,
    visibility: VisibilityScope,
) -> NewEvent {
    NewEvent {
        event_type: kind.into(),
        actor_id: actor.map(Into::into),
        payload,
        visibility,
    }
}

/// 限定事件仅向单个席位投递。
pub(super) fn personal(actor: &str) -> VisibilityScope {
    VisibilityScope::Players {
        targets: vec![actor.into()],
    }
}
