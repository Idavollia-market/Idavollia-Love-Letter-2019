//! 动作校验、卡牌结算、轮次计分与超时兜底
//!
//! 职责：
//!   1. 校验出牌、大臣整理手牌与轮次继续，强制执行女伯爵、侍女与守卫猜牌约束。
//!   2. 结算全部 10 种角色牌效果、平点比弃牌和、间谍标记与终局判定。
//!   3. 为当前持麦玩家生成确定性超时兜底动作。
//!
//! 约束：
//!   - 打出牌与大臣整理绝不消耗随机数；仅在开启新一轮洗牌时使用房间随机流。

use alloc::{borrow::ToOwned, format, string::String, vec::Vec};
use plugin_sdk::{PluginRng, abi::*};
use serde_json::{Map, Value, json};

use super::{
    cards::{Card, Role},
    state::{
        Board, DiscardReason, DiscardRecord, LastPlayed, PriestPeek, RoundOutcome, ShowdownEntry,
        Stage, event, personal,
    },
};

/// 已通过资格、载荷和规则检查的动作。
pub(super) enum Action {
    Play {
        card_id: String,
        target_id: Option<String>,
        guess: Option<Role>,
    },
    Keep {
        card_id: String,
        bottom: [String; 2],
    },
    Continue,
}

/// 同一校验错误可转为面向玩家/模型的纠错结果，也可直接拒绝执行。
pub(super) struct Rejection(&'static str, &'static str, &'static str);

impl Rejection {
    /// 转换为协议校验结果。
    pub(super) fn validation(self) -> ValidationResult {
        ValidationResult::Invalid {
            code: self.0.into(),
            message: self.1.into(),
            hint: Some(self.2.into()),
        }
    }

    /// 转换为直接执行时的错误响应。
    pub(super) fn abi(self) -> AbiError {
        AbiError::new(self.0, self.1)
    }
}

impl Board {
    /// 验证动作合法性并提取已核验的参数。
    pub(super) fn parse_action(
        &self,
        actor: &str,
        action: &GameAction,
    ) -> Result<Action, Rejection> {
        if self.stage == Stage::MatchOver {
            return Err(Rejection(
                "match_over",
                "本场对局已经终局",
                "请开启新对局或查看复盘。",
            ));
        }
        if !self.can_actor_act(actor) {
            return Err(Rejection(
                "not_your_turn",
                "当前不是你的行动回合",
                "请等待轮到你持麦后再提交动作。",
            ));
        }
        match (self.stage, action.action_type.as_str()) {
            (Stage::Play, "play") => self.parse_play(actor, &action.payload),
            (Stage::Chancellor, "keep") => self.parse_keep(actor, &action.payload),
            (Stage::RoundResult, "continue") => {
                if !action.payload.as_object().is_some_and(Map::is_empty) {
                    return Err(Rejection(
                        "invalid_payload",
                        "continue 动作不接受额外参数",
                        "请提交空对象 {}。",
                    ));
                }
                Ok(Action::Continue)
            }
            _ => Err(Rejection(
                "invalid_action",
                "当前阶段不支持该动作",
                "请从当前视图允许的动作中选择。",
            )),
        }
    }

    fn parse_play(&self, actor: &str, payload: &Value) -> Result<Action, Rejection> {
        let object = payload.as_object().ok_or(Rejection(
            "invalid_payload",
            "出牌载荷必须是 JSON 对象",
            "请提交包含 card_id 的对象。",
        ))?;
        for key in object.keys() {
            if !matches!(key.as_str(), "card_id" | "target_id" | "guess") {
                return Err(Rejection(
                    "unknown_field",
                    "出牌载荷包含未知字段",
                    "play 载荷只允许 card_id、target_id 和 guess。",
                ));
            }
        }
        let card_id = object
            .get("card_id")
            .and_then(Value::as_str)
            .ok_or(Rejection(
                "missing_card_id",
                "必须提供要打出的 card_id",
                "请从自己的手牌编号中选择一张牌。",
            ))?;
        let hand = self.hands.get(actor).ok_or(Rejection(
            "invalid_actor",
            "当前席位没有手牌",
            "请确认参战席位状态。",
        ))?;
        let card = hand
            .iter()
            .find(|card| card.id == card_id)
            .ok_or(Rejection(
                "card_not_in_hand",
                "你并未持有该编号的手牌",
                "只能打出你自己手牌中的 card_id。",
            ))?;

        // 女伯爵强制约束优先于目标与猜牌校验，直接给出明确纠错提示。
        if self.countess_forced(actor) && card.role != Role::Countess {
            return Err(Rejection(
                "countess_required",
                "同时握有女伯爵与国王或王子时，必须打出女伯爵",
                "你同时持有女伯爵和国王或王子，这一手必须打出女伯爵（8）。",
            ));
        }

        let target_id = match object.get("target_id") {
            None | Some(Value::Null) => None,
            Some(Value::String(id)) => Some(id.as_str()),
            Some(_) => {
                return Err(Rejection(
                    "invalid_target",
                    "target_id 必须是席位标识字符串或 null",
                    "请从合法目标席位中选择。",
                ));
            }
        };

        let raw_guess = match object.get("guess") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let rank = value
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or(Rejection(
                        "invalid_guess",
                        "guess 必须是 0 或 2 到 9 的角色编号",
                        "守卫声明的角色编号必须是非守卫整数（0、2–9）。",
                    ))?;
                Some(rank)
            }
        };

        let guess = match card.role {
            Role::Spy | Role::Handmaid | Role::Chancellor | Role::Countess | Role::Princess => {
                if target_id.is_some() {
                    return Err(Rejection(
                        "unexpected_target",
                        "这张牌不需要选择目标",
                        "请取消目标选择，只提交自己的 card_id。",
                    ));
                }
                if raw_guess.is_some() {
                    return Err(Rejection(
                        "unexpected_guess",
                        "只有守卫才能提交 guess",
                        "请不要附加 guess 字段。",
                    ));
                }
                None
            }
            Role::Guard => {
                let valid_targets = self.other_targets(actor);
                if valid_targets.is_empty() {
                    if target_id.is_some() {
                        return Err(Rejection(
                            "all_targets_protected",
                            "其余存活玩家均受侍女保护，不能指定目标",
                            "当前无可指定目标，请不选目标直接打出守卫。",
                        ));
                    }
                    if raw_guess.is_some() {
                        return Err(Rejection(
                            "unexpected_guess",
                            "没有可指定目标时无需声明角色",
                            "请不选目标且不填 guess 直接打出守卫。",
                        ));
                    }
                    None
                } else {
                    let target = target_id.ok_or(Rejection(
                        "missing_target",
                        "打出守卫必须指定另一名未被侍女保护的存活玩家",
                        "请选择一名未受侍女保护的其他存活席位作为 target_id。",
                    ))?;
                    self.validate_other_target(actor, target)?;
                    let rank = raw_guess.ok_or(Rejection(
                        "missing_guess",
                        "打出守卫必须声明一张非守卫角色编号",
                        "请在 guess 中填写 0 或 2 到 9 的角色编号。",
                    ))?;
                    if rank == Role::Guard.rank() {
                        return Err(Rejection(
                            "guard_cannot_guess_guard",
                            "守卫不能声明 1·守卫",
                            "请从 0、2–9 中选择一个非守卫角色编号。",
                        ));
                    }
                    let role = Role::from_rank(rank).ok_or(Rejection(
                        "invalid_guess",
                        "声明的角色编号超出 0–9 范围",
                        "请从 0、2–9 中选择一个非守卫角色编号。",
                    ))?;
                    Some(role)
                }
            }
            Role::Priest | Role::Baron | Role::King => {
                if raw_guess.is_some() {
                    return Err(Rejection(
                        "unexpected_guess",
                        "只有守卫才能提交 guess",
                        "请不要附加 guess 字段。",
                    ));
                }
                let valid_targets = self.other_targets(actor);
                if valid_targets.is_empty() {
                    if target_id.is_some() {
                        return Err(Rejection(
                            "all_targets_protected",
                            "其余存活玩家均受侍女保护，不能指定目标",
                            "当前无可指定目标，请不选目标直接打出此牌。",
                        ));
                    }
                } else {
                    let target = target_id.ok_or(Rejection(
                        "missing_target",
                        "打出此牌必须指定另一名未被侍女保护的存活玩家",
                        "请选择一名未受侍女保护的其他存活席位作为 target_id。",
                    ))?;
                    self.validate_other_target(actor, target)?;
                }
                None
            }
            Role::Prince => {
                if raw_guess.is_some() {
                    return Err(Rejection(
                        "unexpected_guess",
                        "只有守卫才能提交 guess",
                        "请不要附加 guess 字段。",
                    ));
                }
                let target = target_id.ok_or(Rejection(
                    "missing_target",
                    "打出王子必须指定一名未被侍女保护的存活玩家（可选自己）",
                    "请选择一名未受侍女保护的存活席位，或选择自己。",
                ))?;
                if !self.alive.contains(target) {
                    return Err(Rejection(
                        "invalid_target",
                        "目标席位不存在或已出局",
                        "请选择本轮仍存活且未受侍女保护的玩家。",
                    ));
                }
                if self.protected.contains(target) {
                    return Err(Rejection(
                        "target_protected",
                        "不能以侍女保护中的玩家为目标",
                        "该玩家处于侍女保护中，请改选其他存活玩家或自己。",
                    ));
                }
                None
            }
        };

        Ok(Action::Play {
            card_id: card_id.into(),
            target_id: target_id.map(Into::into),
            guess,
        })
    }

    fn validate_other_target(&self, actor: &str, target: &str) -> Result<(), Rejection> {
        if target == actor {
            return Err(Rejection(
                "self_target_forbidden",
                "这张牌不能以自己为目标",
                "请选择另一名未受侍女保护的存活玩家。",
            ));
        }
        if !self.alive.contains(target) {
            return Err(Rejection(
                "invalid_target",
                "目标席位不存在或已出局",
                "请选择另一名仍存活且未受侍女保护的玩家。",
            ));
        }
        if self.protected.contains(target) {
            return Err(Rejection(
                "target_protected",
                "不能以侍女保护中的玩家为目标",
                "该玩家处于侍女保护中，请改选其他未受保护的存活玩家。",
            ));
        }
        Ok(())
    }

    fn parse_keep(&self, actor: &str, payload: &Value) -> Result<Action, Rejection> {
        let object = payload.as_object().ok_or(Rejection(
            "invalid_payload",
            "整理手牌载荷必须是 JSON 对象",
            "请提交包含 card_id 和 bottom 的对象。",
        ))?;
        if object.len() != 2 || !object.contains_key("card_id") || !object.contains_key("bottom") {
            return Err(Rejection(
                "invalid_payload",
                "keep 载荷必须恰好包含 card_id 与 bottom",
                "请提交要保留的 card_id，以及按牌库底顺序排列的两张牌 bottom。",
            ));
        }
        let card_id = object
            .get("card_id")
            .and_then(Value::as_str)
            .ok_or(Rejection(
                "invalid_card_id",
                "card_id 必须是字符串",
                "请从三张手牌中选择一张保留。",
            ))?;
        let bottom = object
            .get("bottom")
            .and_then(Value::as_array)
            .filter(|items| items.len() == 2)
            .ok_or(Rejection(
                "invalid_bottom",
                "bottom 必须是包含两张牌编号的数组",
                "请按放回牌库底的顺序提交其余两张牌编号。",
            ))?;
        let b0 = bottom[0].as_str().ok_or(Rejection(
            "invalid_bottom",
            "bottom 中的元素必须是牌编号字符串",
            "请使用你手中其余两张牌的 card_id。",
        ))?;
        let b1 = bottom[1].as_str().ok_or(Rejection(
            "invalid_bottom",
            "bottom 中的元素必须是牌编号字符串",
            "请使用你手中其余两张牌的 card_id。",
        ))?;
        if card_id == b0 || card_id == b1 || b0 == b1 {
            return Err(Rejection(
                "duplicate_cards",
                "保留牌与放回牌库底的两张牌不能重复",
                "三张牌须各出现一次：1 张保留，2 张放回牌库底。",
            ));
        }
        let hand = self.hands.get(actor).ok_or(Rejection(
            "invalid_actor",
            "当前席位没有手牌",
            "请确认整理手牌席位状态。",
        ))?;
        if hand.len() != 3
            || !hand.iter().any(|c| c.id == card_id)
            || !hand.iter().any(|c| c.id == b0)
            || !hand.iter().any(|c| c.id == b1)
        {
            return Err(Rejection(
                "cards_mismatch",
                "提交的三张牌与你当前手牌不一致",
                "请从你当前持有的三张手牌编号中分配保留与放回顺序。",
            ));
        }
        Ok(Action::Keep {
            card_id: card_id.into(),
            bottom: [b0.into(), b1.into()],
        })
    }

    /// 仅对当前持麦玩家生成确定性超时兜底动作。
    pub(super) fn fallback(&self, actor: &str) -> Option<GameAction> {
        if !self.can_actor_act(actor) {
            return None;
        }
        let (kind, payload) = match self.stage {
            Stage::Play => {
                let hand = self.hands.get(actor)?;
                let forced_countess = self.countess_forced(actor);
                let chosen = hand
                    .iter()
                    .filter(|card| !forced_countess || card.role == Role::Countess)
                    .min_by_key(|card| card.role.rank())?;
                let payload = match chosen.role {
                    Role::Guard => match self.other_targets(actor).first().copied() {
                        Some(target) => json!({
                            "card_id": chosen.id,
                            "target_id": target,
                            "guess": Role::Priest.rank(),
                        }),
                        None => json!({"card_id": chosen.id}),
                    },
                    Role::Priest | Role::Baron | Role::King => {
                        match self.other_targets(actor).first().copied() {
                            Some(target) => json!({
                                "card_id": chosen.id,
                                "target_id": target,
                            }),
                            None => json!({"card_id": chosen.id}),
                        }
                    }
                    Role::Prince => {
                        let target = self.prince_targets(actor).first().copied()?;
                        json!({
                            "card_id": chosen.id,
                            "target_id": target,
                        })
                    }
                    Role::Spy
                    | Role::Handmaid
                    | Role::Chancellor
                    | Role::Countess
                    | Role::Princess => json!({"card_id": chosen.id}),
                };
                ("play", payload)
            }
            Stage::Chancellor => {
                let hand = self.hands.get(actor)?;
                if hand.len() != 3 {
                    return None;
                }
                // 保留点数最高的一张（同点保留原顺序靠前的），其余两张按原顺序放回牌库底。
                let mut best_index = 0;
                for index in 1..hand.len() {
                    if hand[index].role.rank() > hand[best_index].role.rank() {
                        best_index = index;
                    }
                }
                let bottom: Vec<&str> = hand
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| *index != best_index)
                    .map(|(_, card)| card.id.as_str())
                    .collect();
                (
                    "keep",
                    json!({
                        "card_id": hand[best_index].id,
                        "bottom": bottom,
                    }),
                )
            }
            Stage::RoundResult => ("continue", json!({})),
            Stage::MatchOver => return None,
        };
        Some(GameAction {
            action_type: kind.into(),
            payload,
            client_req_id: None,
            expected_phase_seq: None,
        })
    }

    /// 执行已核验的动作并记录公开与私密事件。
    pub(super) fn apply(
        &mut self,
        actor: &str,
        action: Action,
        rng: &mut impl PluginRng,
        events: &mut Vec<NewEvent>,
    ) -> Result<(), AbiError> {
        match action {
            Action::Play {
                card_id,
                target_id,
                guess,
            } => self.apply_play(actor, &card_id, target_id.as_deref(), guess, events),
            Action::Keep { card_id, bottom } => self.apply_keep(actor, &card_id, &bottom, events),
            Action::Continue => {
                self.round = self
                    .round
                    .checked_add(1)
                    .ok_or_else(|| AbiError::new("round_overflow", "轮次编号超出上限"))?;
                let starter = self.next_starter.clone();
                self.start_round(starter.as_deref(), rng, events)
            }
        }
    }

    fn apply_play(
        &mut self,
        actor: &str,
        card_id: &str,
        target_id: Option<&str>,
        guess: Option<Role>,
        events: &mut Vec<NewEvent>,
    ) -> Result<(), AbiError> {
        let played = self.take_from_hand(actor, card_id)?;
        let actor_name = String::from(self.seat_name(actor));
        let role = played.role;
        if role == Role::Spy {
            self.spy_played.insert(actor.into());
        }

        // 客户端优先显示 summary。保留演出和回放使用的结构化字段。
        let play_index = events.len();
        let mut play_payload = json!({
            "summary": format!("{actor_name}打出{}。", role.name()),
            "round_num": self.round,
            "turn_num": self.turn,
            "rank": role.rank(),
            "role_id": role.asset_id(),
            "name": role.name(),
            "asset_id": role.asset_id(),
        });
        if let Some(target) = target_id {
            play_payload["target_id"] = json!(target);
        }
        if let Some(guessed) = guess {
            play_payload["guess"] = json!(guessed.rank());
            play_payload["guess_name"] = json!(guessed.name());
        }
        events.push(event(
            "card_played",
            Some(actor),
            play_payload,
            VisibilityScope::Public,
        ));
        events.push(event(
            "card_tracked",
            Some(actor),
            json!({"card_id": played.id, "place": "last_played"}),
            personal(actor),
        ));

        let discard_index = self.push_discard(
            actor,
            role,
            DiscardReason::Played,
            format!("{actor_name}打出 {}·{}", role.rank(), role.name()),
        );
        self.last_played = Some(LastPlayed {
            actor_id: actor.into(),
            role,
            caption: format!("{actor_name}打出 {}·{}", role.rank(), role.name()),
        });

        let note: String = match role {
            Role::Spy => format!("{actor_name}打出 0·间谍"),
            Role::Guard => match (target_id, guess) {
                (Some(target), Some(guessed)) => {
                    let target_name = String::from(self.seat_name(target));
                    let target_role = self.single_hand_role(target)?;
                    if target_role == guessed {
                        let revealed = self.eliminate_and_discard(
                            target,
                            "guard_hit",
                            format!(
                                "{target_name}被守卫猜中 {}·{} 出局",
                                target_role.rank(),
                                target_role.name()
                            ),
                            events,
                        )?;
                        format!(
                            "{actor_name}打出 1·守卫，向{target_name}声明 {}·{} 命中，{target_name}亮出 {}·{} 出局",
                            guessed.rank(),
                            guessed.name(),
                            revealed.rank(),
                            revealed.name()
                        )
                    } else {
                        format!(
                            "{actor_name}打出 1·守卫，向{target_name}声明 {}·{} 未命中",
                            guessed.rank(),
                            guessed.name()
                        )
                    }
                }
                _ => format!("{actor_name}打出 1·守卫，其余存活玩家均受侍女保护，无效果"),
            },
            Role::Priest => match target_id {
                Some(target) => {
                    let target_name = String::from(self.seat_name(target));
                    let seen = self.single_hand_role(target)?;
                    self.priest_peeks
                        .entry(actor.into())
                        .or_default()
                        .push(PriestPeek {
                            round_num: self.round,
                            turn_num: self.turn,
                            target_id: target.into(),
                            role: seen,
                        });
                    events.push(event(
                        "priest_peek",
                        Some(actor),
                        json!({
                            "round_num": self.round,
                            "turn_num": self.turn,
                            "target_id": target,
                            "rank": seen.rank(),
                        }),
                        personal(actor),
                    ));
                    format!("{actor_name}打出 2·祭祀，私下查看了{target_name}的手牌")
                }
                None => format!("{actor_name}打出 2·祭祀，其余存活玩家均受侍女保护，无效果"),
            },
            Role::Baron => match target_id {
                Some(target) => {
                    let target_name = String::from(self.seat_name(target));
                    let actor_role = self.single_hand_role(actor)?;
                    let target_role = self.single_hand_role(target)?;
                    if actor_role.rank() > target_role.rank() {
                        let revealed = self.eliminate_and_discard(
                            target,
                            "baron_lost",
                            format!(
                                "{target_name}男爵比点落败，亮出 {}·{} 出局",
                                target_role.rank(),
                                target_role.name()
                            ),
                            events,
                        )?;
                        format!(
                            "{actor_name}打出 3·男爵与{target_name}比点，{target_name}亮出 {}·{} 出局",
                            revealed.rank(),
                            revealed.name()
                        )
                    } else if actor_role.rank() < target_role.rank() {
                        let revealed = self.eliminate_and_discard(
                            actor,
                            "baron_lost",
                            format!(
                                "{actor_name}男爵比点落败，亮出 {}·{} 出局",
                                actor_role.rank(),
                                actor_role.name()
                            ),
                            events,
                        )?;
                        format!(
                            "{actor_name}打出 3·男爵与{target_name}比点，{actor_name}亮出 {}·{} 出局",
                            revealed.rank(),
                            revealed.name()
                        )
                    } else {
                        events.push(event(
                            "baron_tie",
                            Some(actor),
                            json!({
                                "summary": format!("{actor_name}与{target_name}比点相同，双方均留在本轮。"),
                                "round_num": self.round,
                                "actor_id": actor,
                                "target_id": target,
                            }),
                            VisibilityScope::Public,
                        ));
                        format!("{actor_name}打出 3·男爵与{target_name}比点平点，双方均未出局")
                    }
                }
                None => format!("{actor_name}打出 3·男爵，其余存活玩家均受侍女保护，无效果"),
            },
            Role::Handmaid => {
                self.protected.insert(actor.into());
                format!("{actor_name}打出 4·侍女，获得保护直至下回合开始")
            }
            Role::Prince => {
                let target = target_id
                    .ok_or_else(|| AbiError::new("missing_target", "王子结算缺少目标席位"))?;
                let target_name = String::from(self.seat_name(target));
                let discarded = self.pop_only_hand_card(target)?;
                if discarded.role == Role::Spy {
                    self.spy_played.insert(target.into());
                }
                events.push(event(
                    "card_discarded",
                    Some(target),
                    json!({
                        "summary": format!("{}弃掉了{}。", self.seat_name(target), discarded.role.name()),
                        "round_num": self.round,
                        "by_actor_id": actor,
                        "rank": discarded.role.rank(),
                        "role_id": discarded.role.asset_id(),
                        "name": discarded.role.name(),
                        "asset_id": discarded.role.asset_id(),
                    }),
                    VisibilityScope::Public,
                ));
                events.push(event(
                    "card_tracked",
                    Some(target),
                    json!({"card_id": discarded.id, "place": "discard"}),
                    personal(target),
                ));
                self.push_discard(
                    target,
                    discarded.role,
                    DiscardReason::PrinceDiscard,
                    format!(
                        "{target_name}因{actor_name}的 5·王子弃掉 {}·{}",
                        discarded.role.rank(),
                        discarded.role.name()
                    ),
                );
                if discarded.role == Role::Princess {
                    self.alive.remove(target);
                    self.protected.remove(target);
                    events.push(event(
                        "player_eliminated",
                        Some(target),
                        json!({
                            "round_num": self.round,
                            "target_id": target,
                            "reason": "princess_discarded",
                            "summary": format!("{}因弃掉公主而出局。", self.seat_name(target)),
                        }),
                        VisibilityScope::Public,
                    ));
                    format!(
                        "{actor_name}打出 5·王子指定{target_name}，{target_name}弃掉 9·公主 立即出局"
                    )
                } else {
                    let (drawn, from_set_aside) = if !self.deck.is_empty() {
                        (Some(self.deck.remove(0)), false)
                    } else {
                        (self.set_aside.take(), true)
                    };
                    if let Some(card) = drawn {
                        events.push(event(
                            "card_drawn",
                            Some(target),
                            json!({
                                "round_num": self.round,
                                "card_id": card.id,
                                "rank": card.role.rank(),
                                "from_set_aside": from_set_aside,
                            }),
                            personal(target),
                        ));
                        self.hands
                            .get_mut(target)
                            .expect("目标席位已初始化手牌")
                            .push(card);
                    }
                    if from_set_aside {
                        format!(
                            "{actor_name}打出 5·王子指定{target_name}，{target_name}弃掉 {}·{} 并暗抽了暗置牌",
                            discarded.role.rank(),
                            discarded.role.name()
                        )
                    } else {
                        format!(
                            "{actor_name}打出 5·王子指定{target_name}，{target_name}弃掉 {}·{} 并重抽 1 张",
                            discarded.role.rank(),
                            discarded.role.name()
                        )
                    }
                }
            }
            Role::Chancellor => {
                if self.deck.len() >= 2 {
                    let first = self.deck.remove(0);
                    let second = self.deck.remove(0);
                    events.push(event(
                        "chancellor_drew",
                        Some(actor),
                        json!({
                            "round_num": self.round,
                            "cards": [
                                {"card_id": first.id, "rank": first.role.rank()},
                                {"card_id": second.id, "rank": second.role.rank()},
                            ],
                        }),
                        personal(actor),
                    ));
                    let hand = self.hands.get_mut(actor).expect("当前席位已初始化手牌");
                    hand.push(first);
                    hand.push(second);
                    self.stage = Stage::Chancellor;
                    let note = format!("{actor_name}打出 6·大臣，抽了 2 张牌，正在整理手牌");
                    self.discards[discard_index].detail = note.clone();
                    events[play_index].payload["summary"] = json!(note);
                    self.last_public_note = note;
                    return Ok(());
                } else if self.deck.len() == 1 {
                    // 牌库仅余 1 张，不足三张手牌不进入整理阶段：抽 1 张后保留高点、另一张置回牌库底。
                    let drawn = self.deck.remove(0);
                    let existing = self.pop_only_hand_card(actor)?;
                    let (kept, returned) = if drawn.role.rank() > existing.role.rank() {
                        (drawn, existing)
                    } else {
                        (existing, drawn)
                    };
                    events.push(event(
                        "chancellor_resolved",
                        Some(actor),
                        json!({
                            "round_num": self.round,
                            "kept_card_id": kept.id,
                            "kept_rank": kept.role.rank(),
                            "returned_rank": returned.role.rank(),
                        }),
                        personal(actor),
                    ));
                    self.hands
                        .get_mut(actor)
                        .expect("当前席位已初始化手牌")
                        .push(kept);
                    self.deck.push(returned);
                    format!("{actor_name}打出 6·大臣，牌库仅余 1 张，抽 1 张并放回 1 张到牌库底")
                } else {
                    format!("{actor_name}打出 6·大臣，牌库已空未能抽牌")
                }
            }
            Role::King => match target_id {
                Some(target) => {
                    let target_name = String::from(self.seat_name(target));
                    let actor_card = self.pop_only_hand_card(actor)?;
                    let target_card = self.pop_only_hand_card(target)?;
                    events.push(event(
                        "hands_swapped",
                        Some(actor),
                        json!({
                            "summary": format!("{actor_name}与{target_name}交换了手牌。"),
                            "round_num": self.round,
                            "actor_id": actor,
                            "target_id": target,
                        }),
                        VisibilityScope::Public,
                    ));
                    events.push(event(
                        "card_received",
                        Some(actor),
                        json!({
                            "round_num": self.round,
                            "from": target,
                            "card_id": target_card.id,
                            "rank": target_card.role.rank(),
                        }),
                        personal(actor),
                    ));
                    events.push(event(
                        "card_received",
                        Some(target),
                        json!({
                            "round_num": self.round,
                            "from": actor,
                            "card_id": actor_card.id,
                            "rank": actor_card.role.rank(),
                        }),
                        personal(target),
                    ));
                    self.hands
                        .get_mut(actor)
                        .expect("当前席位已初始化手牌")
                        .push(target_card);
                    self.hands
                        .get_mut(target)
                        .expect("目标席位已初始化手牌")
                        .push(actor_card);
                    format!("{actor_name}打出 7·国王，与{target_name}秘密交换了手牌")
                }
                None => format!("{actor_name}打出 7·国王，其余存活玩家均受侍女保护，无效果"),
            },
            Role::Countess => format!("{actor_name}打出 8·女伯爵"),
            Role::Princess => {
                self.alive.remove(actor);
                self.protected.remove(actor);
                if let Some(remaining) = self.hands.get_mut(actor).and_then(Vec::pop) {
                    if remaining.role == Role::Spy {
                        self.spy_played.insert(actor.into());
                    }
                    self.push_discard(
                        actor,
                        remaining.role,
                        DiscardReason::EliminatedReveal,
                        format!(
                            "{actor_name}打出 9·公主出局，亮出剩余手牌 {}·{}",
                            remaining.role.rank(),
                            remaining.role.name()
                        ),
                    );
                }
                events.push(event(
                    "player_eliminated",
                    Some(actor),
                    json!({
                        "round_num": self.round,
                        "target_id": actor,
                        "reason": "princess_played",
                    "summary": format!("{actor_name}因打出公主而出局。"),
                    }),
                    VisibilityScope::Public,
                ));
                format!("{actor_name}打出 9·公主，立即出局")
            }
        };

        self.discards[discard_index].detail = note.clone();
        // 有单独的结算事件时，出牌行只描述动作，避免重复播报结果。
        if !events[play_index + 1..].iter().any(|e| e.visibility == VisibilityScope::Public) {
            events[play_index].payload["summary"] = json!(note);
        } else if let Some(target) = target_id {
            let target_name = self.seat_name(target);
            events[play_index].payload["summary"] = json!(match guess {
                Some(g) => format!("{actor_name}打出守卫，猜{target_name}持有{}。", g.name()),
                None => format!("{actor_name}对{target_name}打出{}。", role.name()),
            });
        }
        self.last_public_note = note;
        self.finish_turn(actor, events)
    }

    fn apply_keep(
        &mut self,
        actor: &str,
        card_id: &str,
        bottom: &[String; 2],
        events: &mut Vec<NewEvent>,
    ) -> Result<(), AbiError> {
        let kept = self.take_from_hand(actor, card_id)?;
        let first_bottom = self.take_from_hand(actor, &bottom[0])?;
        let second_bottom = self.take_from_hand(actor, &bottom[1])?;
        self.hands
            .get_mut(actor)
            .expect("整理手牌席位已初始化")
            .push(kept);
        // 按玩家提交的顺序依次压入牌库底：bottom[0] 先被抽到，bottom[1] 位于最底端。
        self.deck.push(first_bottom);
        self.deck.push(second_bottom);
        events.push(event(
            "chancellor_completed",
            Some(actor),
            json!({
                "summary": format!("{}整理完手牌，将两张牌放回牌库底。", self.seat_name(actor)),
                "round_num": self.round,
                "returned_count": 2,
            }),
            VisibilityScope::Public,
        ));
        let actor_name = self.seat_name(actor);
        self.last_public_note = format!("{actor_name}完成 6·大臣整理，将 2 张牌放回牌库底");
        self.finish_turn(actor, events)
    }

    /// 回合结束后检查是否仅剩一人或牌库已空；否则交由下一存活席位抽 1 张继续。
    fn finish_turn(&mut self, actor: &str, events: &mut Vec<NewEvent>) -> Result<(), AbiError> {
        if self.alive.len() <= 1 || self.deck.is_empty() {
            return self.conclude_round(events);
        }
        let next = self
            .clockwise_other_living(actor)
            .into_iter()
            .next()
            .ok_or_else(|| AbiError::new("invalid_state", "找不到下一名存活玩家"))?
            .to_owned();
        // 侍女保护在下一回合开始时解除。
        self.protected.remove(&next);
        let drawn = self.deck.remove(0);
        events.push(event(
            "card_drawn",
            Some(&next),
            json!({
                "round_num": self.round,
                "card_id": drawn.id,
                "rank": drawn.role.rank(),
                "from_set_aside": false,
            }),
            personal(&next),
        ));
        self.hands
            .get_mut(&next)
            .expect("下一存活席位已初始化手牌")
            .push(drawn);
        self.turn += 1;
        self.active_player = next;
        self.stage = Stage::Play;
        Ok(())
    }

    /// 结算本轮胜者标记与间谍额外标记，若有人达到目标则直接进入终局。
    fn conclude_round(&mut self, events: &mut Vec<NewEvent>) -> Result<(), AbiError> {
        let living: Vec<String> = self.living().map(Into::into).collect();
        let mut showdown = Vec::with_capacity(living.len());
        for id in &living {
            let role = self.single_hand_role(id)?;
            showdown.push(ShowdownEntry {
                actor_id: id.clone(),
                role,
            });
        }

        let (reason, round_winners) = if living.len() <= 1 {
            ("last_standing", living.clone())
        } else {
            let max_rank = showdown
                .iter()
                .map(|entry| entry.role.rank())
                .max()
                .unwrap_or(0);
            let winners = showdown
                .iter()
                .filter(|entry| entry.role.rank() == max_rank)
                .map(|entry| entry.actor_id.clone())
                .collect();
            ("deck_empty", winners)
        };

        for winner in &round_winners {
            *self.tokens.entry(winner.clone()).or_default() += 1;
        }

        // 间谍奖励独立结算：本轮结束时仍未出局，且全场只有自己打出或弃掉过间谍。
        let spy_winner = if self.spy_played.len() == 1 {
            let candidate = self
                .spy_played
                .iter()
                .next()
                .expect("集合长度为 1 必有元素")
                .clone();
            if self.alive.contains(&candidate) {
                *self.tokens.entry(candidate.clone()).or_default() += 1;
                Some(candidate)
            } else {
                None
            }
        } else {
            None
        };

        let winner_names: Vec<_> = round_winners.iter().map(|id| self.seat_name(id)).collect();
        let mut round_summary = if reason == "last_standing" {
            format!(
                "第 {} 轮结束，仅剩{}存活，获得 1 枚钟情标记",
                self.round,
                winner_names.join("、")
            )
        } else {
            let details: Vec<_> = showdown
                .iter()
                .map(|entry| {
                    format!(
                        "{}({}·{})",
                        self.seat_name(&entry.actor_id),
                        entry.role.rank(),
                        entry.role.name()
                    )
                })
                .collect();
            let outcome = if round_winners.len() > 1 {
                "手牌点数相同，各得 1 枚钟情标记"
            } else {
                "获胜得 1 枚钟情标记"
            };
            format!(
                "第 {} 轮牌库已空比点（{}），{}{outcome}",
                self.round,
                details.join("，"),
                winner_names.join("、")
            )
        };
        if let Some(spy) = &spy_winner {
            round_summary.push_str(&format!(
                "；{}独占间谍额外获得 1 枚钟情标记",
                self.seat_name(spy)
            ));
        }

        let public_showdown: Vec<_> = showdown
            .iter()
            .map(|entry| {
                json!({
                    "actor_id": entry.actor_id,
                    "rank": entry.role.rank(),
                    "role_id": entry.role.asset_id(),
                    "name": entry.role.name(),
                    "asset_id": entry.role.asset_id(),
                })
            })
            .collect();

        events.push(event(
            "round_finished",
            None,
            json!({
                "round_num": self.round,
                "reason": reason,
                "round_winners": round_winners,
                "spy_winner": spy_winner,
                "tokens": self.tokens,
                "showdown": public_showdown,
                "summary": format!("{}。累计标记 {}", round_summary, self.seats.iter()
                    .map(|s| format!("{} {}/{}", s.display_name, self.tokens.get(&s.actor_id).copied().unwrap_or(0), self.target_tokens))
                    .collect::<Vec<_>>().join("、")),
            }),
            VisibilityScope::Public,
        ));

        self.next_starter = round_winners
            .first()
            .cloned()
            .or_else(|| self.seats.first().map(|seat| seat.actor_id.clone()));
        self.round_outcome = Some(RoundOutcome {
            round_num: self.round,
            reason: reason.into(),
            round_winners,
            spy_winner,
            showdown,
            summary: round_summary.clone(),
        });
        self.last_public_note = round_summary;

        if self.victory().is_some() {
            self.stage = Stage::MatchOver;
        } else {
            self.stage = Stage::RoundResult;
            if let Some(starter) = &self.next_starter {
                self.active_player = starter.clone();
            }
        }
        Ok(())
    }

    fn take_from_hand(&mut self, actor: &str, card_id: &str) -> Result<Card, AbiError> {
        let hand = self
            .hands
            .get_mut(actor)
            .ok_or_else(|| AbiError::new("invalid_state", "席位缺少手牌记录"))?;
        let index = hand
            .iter()
            .position(|card| card.id == card_id)
            .ok_or_else(|| AbiError::new("invalid_state", "手牌中找不到指定牌编号"))?;
        Ok(hand.remove(index))
    }

    fn pop_only_hand_card(&mut self, actor: &str) -> Result<Card, AbiError> {
        let hand = self
            .hands
            .get_mut(actor)
            .ok_or_else(|| AbiError::new("invalid_state", "席位缺少手牌记录"))?;
        if hand.len() != 1 {
            return Err(AbiError::new("invalid_state", "预期席位恰好持有 1 张手牌"));
        }
        Ok(hand.remove(0))
    }

    fn single_hand_role(&self, actor: &str) -> Result<Role, AbiError> {
        let hand = self
            .hands
            .get(actor)
            .ok_or_else(|| AbiError::new("invalid_state", "席位缺少手牌记录"))?;
        if hand.len() != 1 {
            return Err(AbiError::new(
                "invalid_state",
                "预期存活席位恰好持有 1 张手牌",
            ));
        }
        Ok(hand[0].role)
    }

    fn eliminate_and_discard(
        &mut self,
        target: &str,
        reason: &str,
        detail: String,
        events: &mut Vec<NewEvent>,
    ) -> Result<Role, AbiError> {
        let revealed = self.pop_only_hand_card(target)?;
        if revealed.role == Role::Spy {
            self.spy_played.insert(target.into());
        }
        events.push(event(
            "card_tracked",
            Some(target),
            json!({"card_id": revealed.id, "place": "discard"}),
            personal(target),
        ));
        self.alive.remove(target);
        self.protected.remove(target);
        self.push_discard(
            target,
            revealed.role,
            DiscardReason::EliminatedReveal,
            detail,
        );
        events.push(event(
            "player_eliminated",
            Some(target),
            json!({
                "round_num": self.round,
                "target_id": target,
                "reason": reason,
                "summary": format!("{}亮出{}，本轮出局。", self.seat_name(target), revealed.role.name()),
                "revealed_rank": revealed.role.rank(),
                "revealed_role_id": revealed.role.asset_id(),
                "revealed_name": revealed.role.name(),
                "revealed_asset_id": revealed.role.asset_id(),
            }),
            VisibilityScope::Public,
        ));
        Ok(revealed.role)
    }

    fn push_discard(
        &mut self,
        actor: &str,
        role: Role,
        reason: DiscardReason,
        detail: String,
    ) -> usize {
        let seq = self.discards.len() as u32 + 1;
        self.discards.push(DiscardRecord {
            seq,
            actor_id: actor.into(),
            role,
            reason,
            detail,
        });
        self.discards.len() - 1
    }
}
