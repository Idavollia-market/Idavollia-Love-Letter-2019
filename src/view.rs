//! 权限投影、声明式界面指令
//!
//! 职责：
//!   1. 按参战席位、普通观众与特权复盘权限裁剪公开与私密字段。
//!   2. 生成操作栏、响应式布局树、椭圆牌桌和按住查看的秘密抽屉。
//!
//! 约束：
//!   - `public_state` 绝不包含牌库顺序、暗置牌或任何手牌编号。
//!   - 玩家私有手牌的图片面板和祭祀查验记录只下发给对应本人。

use alloc::{collections::BTreeMap, format, string::String, vec, vec::Vec};
use plugin_sdk::abi::*;
use serde_json::{Value, json};

use super::{
    cards::{Card, Role},
    state::{Board, DISCARD_TOP_ANCHOR, LAST_PLAYED_ANCHOR, Stage},
};

impl Board {
    /// 判断查看者是否为本局已注册的参战玩家。
    pub(super) fn is_player(&self, viewer: &ViewerContext) -> bool {
        viewer.access == ViewerAccess::Player && self.has_seat(&viewer.viewer_id)
    }

    /// 判断查看者是否具有主持人或授权观战/复盘视角。
    fn privileged(viewer: &ViewerContext) -> bool {
        matches!(
            viewer.access,
            ViewerAccess::GameMaster
                | ViewerAccess::AuthorizedSpectator
                | ViewerAccess::AuthorizedReplay
        )
    }

    /// 所有查看者共享同一份严格脱敏的公开状态，仅保留决策必需事实并省略常态空壳键。
    pub(super) fn public_state(&self) -> Value {
        let mut public = serde_json::Map::new();
        public.insert("alive_ids".into(), json!(self.living().collect::<Vec<_>>()));
        public.insert("summary".into(), json!(self.summary_sentence()));
        public.insert("target_tokens".into(), json!(self.target_tokens));
        public.insert("tokens".into(), json!(self.tokens));
        let protected_ids: Vec<&str> = self
            .seats
            .iter()
            .map(|seat| seat.actor_id.as_str())
            .filter(|id| self.protected.contains(*id))
            .collect();
        if !protected_ids.is_empty() {
            public.insert("protected_ids".into(), json!(protected_ids));
        }
        public.insert("deck_remaining".into(), json!(self.deck.len()));
        public.insert(
            "set_aside_remaining".into(),
            json!(self.set_aside.is_some()),
        );
        if !self.discards.is_empty() {
            let discards: Vec<Value> = self
                .discards
                .iter()
                .map(|record| {
                    json!({
                        "seq": record.seq,
                        "actor_id": record.actor_id,
                        "rank": record.role.rank(),
                        "name": record.role.name(),
                        "reason": record.reason,
                        "detail": record.detail,
                    })
                })
                .collect();
            public.insert("discards".into(), Value::Array(discards));
        }
        if let Some(last) = &self.last_played {
            public.insert(
                "last_played".into(),
                json!({
                    "actor_id": last.actor_id,
                    "rank": last.role.rank(),
                    "name": last.role.name(),
                }),
            );
        }
        if let Some(outcome) = &self.round_outcome {
            let showdown: Vec<Value> = outcome
                .showdown
                .iter()
                .map(|entry| {
                    json!({
                        "actor_id": entry.actor_id,
                        "rank": entry.role.rank(),
                        "name": entry.role.name(),
                    })
                })
                .collect();
            let mut result = serde_json::Map::new();
            result.insert("round_num".into(), json!(outcome.round_num));
            result.insert("reason".into(), json!(outcome.reason));
            result.insert("round_winners".into(), json!(outcome.round_winners));
            if let Some(spy_winner) = &outcome.spy_winner {
                result.insert("spy_winner".into(), json!(spy_winner));
            }
            result.insert("showdown".into(), Value::Array(showdown));
            result.insert("summary".into(), json!(outcome.summary));
            public.insert("round_result".into(), Value::Object(result));
        }
        if let Some(victory) = self.victory() {
            public.insert("victory".into(), json!(victory));
        }
        Value::Object(public)
    }

    /// 私有投影；仅放本人手牌编号、点数与本人祭祀查验，省略未触发的可选字段。
    pub(super) fn private_state(&self, viewer: &ViewerContext) -> Value {
        if Self::privileged(viewer) {
            let hands: BTreeMap<&str, Vec<Value>> = self
                .seats
                .iter()
                .map(|seat| {
                    let cards = self
                        .hands
                        .get(&seat.actor_id)
                        .into_iter()
                        .flatten()
                        .map(private_card_value)
                        .collect();
                    (seat.actor_id.as_str(), cards)
                })
                .collect();
            let mut god = serde_json::Map::new();
            god.insert("hands".into(), json!(hands));
            if let Some(set_aside) = self.set_aside.as_ref() {
                god.insert("set_aside".into(), private_card_value(set_aside));
            }
            god.insert("deck_remaining".into(), json!(self.deck.len()));
            return Value::Object(god);
        }
        if !self.is_player(viewer) {
            return json!({});
        }
        let actor = viewer.viewer_id.as_str();
        let hand: Vec<Value> = self
            .hands
            .get(actor)
            .into_iter()
            .flatten()
            .map(private_card_value)
            .collect();
        let priest_peeks: Vec<Value> = self
            .priest_peeks
            .get(actor)
            .into_iter()
            .flatten()
            .map(|peek| {
                json!({
                    "round_num": peek.round_num,
                    "turn_num": peek.turn_num,
                    "target_id": peek.target_id,
                    "rank": peek.role.rank(),
                })
            })
            .collect();
        let mut private = serde_json::Map::new();
        private.insert("hand".into(), Value::Array(hand));
        if !priest_peeks.is_empty() {
            private.insert("priest_peeks".into(), Value::Array(priest_peeks));
        }
        if self.stage == Stage::Chancellor && self.active_player == actor {
            private.insert("chancellor_pending".into(), json!(true));
        }
        Value::Object(private)
    }

    /// 构造指定查看者的裁剪视图与标准 SDUI 指令。
    pub(super) fn project(&self, viewer: ViewerContext) -> ProjectedView {
        let private_state = self.private_state(&viewer);
        let mut actions = Vec::new();
        let mut ui = vec![self.table_scene(&viewer)];

        if self.is_player(&viewer) {
            let actor = viewer.viewer_id.as_str();
            if self.can_actor_act(actor) {
                self.offer_actions(actor, &mut actions);
            }
            ui.push(UiDirective::SecretDrawer {
                entries: self.player_secret_entries(actor),
                press_to_reveal: true,
            });
        } else if Self::privileged(&viewer) {
            ui.push(UiDirective::SecretDrawer {
                entries: self.privileged_secret_entries(),
                press_to_reveal: false,
            });
        }

        ProjectedView {
            room_id: self.room_id.clone(),
            viewer_id: viewer.viewer_id,
            phase: self.stage.id().into(),
            phase_seq: 0,
            round_num: self.round,
            floor_mode: self.stage.floor(),
            active_speaker_id: self.active_speaker(),
            players: self.seats.clone(),
            public_state: self.public_state(),
            private_state,
            allowed_actions: actions,
            ui_directives: ui,
        }
    }

    fn offer_actions(&self, actor: &str, actions: &mut Vec<AllowedAction>) {
        match self.stage {
            Stage::Play => self.offer_play(actor, actions),
            Stage::Chancellor => self.offer_chancellor(actor, actions),
            Stage::RoundResult => actions.push(AllowedAction {
                action_type: "continue".into(),
                label: "开始下一轮".into(),
                payload_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                }),
            }),
            Stage::MatchOver => {}
        }
    }

    fn offer_play(&self, actor: &str, actions: &mut Vec<AllowedAction>) {
        let Some(hand) = self.hands.get(actor) else {
            return;
        };
        let forced_countess = self.countess_forced(actor);
        let mut legal: Vec<_> = hand
            .iter()
            .filter(|card| !forced_countess || card.role == Role::Countess)
            .map(|card| {
                let (required, targets) = self.play_binding(actor, card.role);
                (card, required, targets)
            })
            .collect();
        if legal.is_empty() {
            return;
        }

        let all_target = legal.iter().all(|(_, required, _)| !required.is_empty());
        let any_guess = legal.iter().any(|(_, required, _)| required.len() == 2);
        let any_target = legal.iter().any(|(_, _, targets)| !targets.is_empty());

        // 优先排列所需字段最简单且尽量不直接打出公主的合法牌，便于操作与离线模拟首轮合法。
        legal.sort_by_key(|(card, required, _)| {
            let group = if required.is_empty() {
                if card.role == Role::Princess { 1 } else { 0 }
            } else if required.len() == 1 {
                2
            } else {
                3
            };
            (group, card.role.rank())
        });

        // 顶层只提供字段标签，角色名称来自牌桌候选项，精确组合与枚举由各分支声明。
        let mut properties = serde_json::Map::new();
        properties.insert("card_id".into(), json!({"title": "要打出的手牌"}));

        if any_target {
            properties.insert(
                "target_id".into(),
                json!({
                    "title": if all_target { "目标玩家" } else { "目标玩家（无目标牌可不选）" },
                }),
            );
        }

        if any_guess {
            properties.insert("guess".into(), json!({"title": "声明角色"}));
        }

        let branches: Vec<_> = legal
            .iter()
            .map(|(card, fields, targets)| {
                let mut required = vec!["card_id"];
                required.extend(fields.iter().map(String::as_str));
                let target = if fields.is_empty() {
                    json!({"type": "null"})
                } else {
                    let options: Vec<Value> = targets
                        .iter()
                        .map(|id| json!({"const": id, "title": self.seat_name(id)}))
                        .collect();
                    json!({"type": "string", "oneOf": options})
                };
                let guess = if fields.len() == 2 {
                    let options: Vec<Value> = Role::NON_GUARD_RANKS
                        .into_iter()
                        .filter_map(Role::from_rank)
                        .map(|role| {
                            json!({
                                "const": role.rank(),
                                "title": format!("{}·{}", role.rank(), role.name())
                            })
                        })
                        .collect();
                    json!({"type": "integer", "oneOf": options})
                } else {
                    json!({"type": "null"})
                };
                json!({
                    "additionalProperties": false,
                    "required": required,
                    "properties": {"card_id": {"const": card.id}, "target_id": target, "guess": guess}
                })
            })
            .collect();
        actions.push(AllowedAction {
            action_type: "play".into(),
            label: "出牌".into(),
            payload_schema: json!({
                "type": "object",
                "properties": properties,
                "oneOf": branches,
            }),
        });
    }

    fn offer_chancellor(&self, actor: &str, actions: &mut Vec<AllowedAction>) {
        let Some(hand) = self.hands.get(actor) else {
            return;
        };
        if hand.len() != 3 {
            return;
        }
        // 将点数最高的牌放首位，其余两张按原顺序组合为首个放回选项，与兜底策略一致。
        let mut best_index = 0;
        for index in 1..hand.len() {
            if hand[index].role.rank() > hand[best_index].role.rank() {
                best_index = index;
            }
        }
        let others: Vec<usize> = (0..3).filter(|&i| i != best_index).collect();
        let order = [best_index, others[0], others[1]];
        let choices: Vec<_> = order
            .iter()
            .map(|&keep| {
                let mut rest = order.into_iter().filter(|&index| index != keep);
                let first = &hand[rest.next().expect("整理时另有两张牌")].id;
                let second = &hand[rest.next().expect("整理时另有两张牌")].id;
                (
                    &hand[keep].id,
                    [json!([first, second]), json!([second, first])],
                )
            })
            .collect();
        let branches: Vec<_> = choices
            .iter()
            .map(|(keep, pairs)| {
                json!({
                    "additionalProperties":false,"required":["card_id","bottom"],
                    "properties":{"card_id":{"const":keep},"bottom":{"enum":pairs}}
                })
            })
            .collect();
        actions.push(AllowedAction {
            action_type: "keep".into(),
            label: "整理手牌".into(),
            payload_schema: json!({
                "type": "object",
                "properties": {
                    "card_id": {"title": "保留的手牌"},
                    "bottom": {"title": "放回牌库底的两张牌（依次置底，前者先被抽到）"},
                },
                "oneOf": branches,
            }),
        });
    }

    fn player_secret_entries(&self, actor: &str) -> Vec<SecretEntry> {
        self.priest_peeks
            .get(actor)
            .into_iter()
            .flatten()
            .map(|peek| {
                secret_card_entry(
                    &format!("祭祀查验 · {}", self.seat_name(&peek.target_id)),
                    peek.role,
                    &format!("第 {} 回合查看到 ", peek.turn_num),
                )
            })
            .collect()
    }

    fn privileged_secret_entries(&self) -> Vec<SecretEntry> {
        let mut entries = Vec::with_capacity(self.seats.len() + 1);
        for seat in &self.seats {
            for card in self.hands.get(&seat.actor_id).into_iter().flatten() {
                entries.push(secret_card_entry(
                    &format!("{} · 手牌", seat.display_name),
                    card.role,
                    "",
                ));
            }
        }
        if let Some(card) = &self.set_aside {
            entries.push(secret_card_entry("本轮暗置牌", card.role, ""));
        }
        entries
    }

    /// 组装当前查看者的椭圆牌桌。手牌编号只出现在本人可打出的点选值里。
    fn table_scene(&self, viewer: &ViewerContext) -> UiDirective {
        let actor = viewer.viewer_id.as_str();
        let mine = self.is_player(viewer);
        let can_act = mine && self.can_actor_act(actor);
        let revealing = matches!(self.stage, Stage::RoundResult | Stage::MatchOver);
        let mut zones = Vec::new();

        zones.push(pile_zone(
            "deck",
            "牌库",
            self.deck.len() as u32,
            if self.deck.is_empty() {
                Vec::new()
            } else {
                vec![back_card("牌库")]
            },
        ));
        zones.push(pile_zone(
            "discard",
            "弃牌",
            self.discards.len() as u32,
            self.discards
                .iter()
                .enumerate()
                .map(|(index, record)| {
                    let mut card = role_card(
                        record.role,
                        Some(format!(
                            "{} · {}",
                            self.seat_name(&record.actor_id),
                            record.reason.label()
                        )),
                    );
                    if index + 1 == self.discards.len() {
                        card.instance_id = Some(DISCARD_TOP_ANCHOR.into());
                    }
                    card
                })
                .collect(),
        ));
        if let Some(last) = &self.last_played {
            let mut card = role_card(last.role, Some(last.caption.clone()));
            card.instance_id = Some(LAST_PLAYED_ANCHOR.into());
            zones.push(center_zone("last_played", "刚打出", vec![card]));
        }
        if mine
            && !revealing
            && let Some(hand) = self.hands.get(actor)
            && !hand.is_empty()
        {
            let chancellor = self.stage == Stage::Chancellor && can_act && hand.len() == 3;
            let label = if chancellor {
                "点一张保留，再按先被抽到的顺序点其余两张"
            } else if self.countess_forced(actor) {
                "必须打出女伯爵"
            } else {
                "你的手牌"
            };
            let cards = hand
                .iter()
                .map(|card| {
                    let legal = !self.countess_forced(actor) || card.role == Role::Countess;
                    let pick = if can_act && legal {
                        let (requires, target_ids) = if chancellor {
                            (vec!["bottom".into()], Vec::new())
                        } else {
                            self.play_binding(actor, card.role)
                        };
                        Some(TablePick {
                            action_type: if chancellor {
                                "keep".into()
                            } else {
                                "play".into()
                            },
                            field: "card_id".into(),
                            value: json!(card.id),
                            requires,
                            target_ids,
                            primary: true,
                            await_drop: None,
                            hint: None,
                            confirm: Some(true),
                        })
                    } else {
                        None
                    };
                    TableCard {
                        instance_id: Some(card.id.clone()),
                        asset_id: card.role.asset_id().into(),
                        alt: format!("{} {}", card.role.rank(), card.role.name()),
                        caption: if can_act && !legal {
                            Some("本回合不能打出".into())
                        } else {
                            None
                        },
                        detail: Some(card.role.card_text().into()),
                        detail_placement: Some(TableCardDetailPlacement::Overlay),
                        face_down: false,
                        pick,
                    }
                })
                .collect();
            zones.push(TableZone {
                id: "hand".into(),
                slot: TableSlot::Hand,
                label: label.into(),
                drops: None,
                tokens: None,
                when_field: None,
                count: None,
                order_field: if chancellor {
                    Some("bottom".into())
                } else {
                    None
                },
                cards,
            });
        }

        if can_act && self.stage == Stage::Play {
            let needs_guess = self
                .hands
                .get(actor)
                .into_iter()
                .flatten()
                .any(|card| card.role == Role::Guard && !self.other_targets(actor).is_empty());
            if needs_guess {
                let cards = Role::NON_GUARD_RANKS
                    .into_iter()
                    .filter_map(Role::from_rank)
                    .map(|role| TableCard {
                        instance_id: None,
                        asset_id: role.asset_id().into(),
                        alt: format!("{} {}", role.rank(), role.name()),
                        caption: Some(format!("{}·{}", role.rank(), role.name())),
                        detail: Some(role.card_text().into()),
                        detail_placement: Some(TableCardDetailPlacement::Overlay),
                        face_down: false,
                        pick: Some(TablePick {
                            action_type: "play".into(),
                            field: "guess".into(),
                            value: json!(role.rank()),
                            requires: Vec::new(),
                            target_ids: Vec::new(),
                            primary: false,
                            await_drop: None,
                            hint: None,
                            confirm: None,
                        }),
                    })
                    .collect();
                zones.push(TableZone {
                    id: "guess".into(),
                    slot: TableSlot::Choices,
                    label: "声明角色".into(),
                    drops: None,
                    tokens: None,
                    when_field: Some("guess".into()),
                    count: None,
                    order_field: None,
                    cards,
                });
            }
        }

        layout(item(StageComponent::TableScene {
            seats: self.table_seats(viewer),
            zones,
        }))
    }

    /// 列出席位在牌桌上的公开状态。本人手牌不在席位上重复摆出。
    fn table_seats(&self, viewer: &ViewerContext) -> Vec<TableSeat> {
        let mine = self.is_player(viewer);
        let revealing = matches!(self.stage, Stage::RoundResult | Stage::MatchOver);
        self.seats
            .iter()
            .map(|seat| {
                let id = seat.actor_id.as_str();
                let alive = self.alive.contains(id);
                let tokens = self.tokens.get(id).copied().unwrap_or(0);
                let mut badges = Vec::new();
                if !alive {
                    badges.push(TableBadge {
                        label: "出局".into(),
                        tone: BadgeTone::Danger,
                    });
                } else if self.protected.contains(id) {
                    badges.push(TableBadge {
                        label: "侍女".into(),
                        tone: BadgeTone::Success,
                    });
                }
                if self.spy_played.contains(id) {
                    badges.push(TableBadge {
                        label: "间谍".into(),
                        tone: BadgeTone::Neutral,
                    });
                }
                let hand = self.hands.get(id).map(Vec::as_slice).unwrap_or(&[]);
                let (shown, concealed) = if revealing {
                    let shown = self
                        .round_outcome
                        .as_ref()
                        .and_then(|outcome| {
                            outcome
                                .showdown
                                .iter()
                                .find(|entry| entry.actor_id == id)
                                .map(|entry| {
                                    let mut card =
                                        role_card(entry.role, Some(entry.role.name().into()));
                                    card.instance_id = Some(format!("showdown:{id}"));
                                    vec![card]
                                })
                        })
                        .unwrap_or_default();
                    (shown, 0)
                } else if mine && viewer.viewer_id == id {
                    (Vec::new(), 0)
                } else {
                    (Vec::new(), hand.len() as u32)
                };
                TableSeat {
                    actor_id: id.into(),
                    status: format!("{tokens}/{}", self.target_tokens),
                    badges,
                    dimmed: !alive,
                    concealed,
                    back_asset: (concealed > 0).then(|| "back".into()),
                    token_asset: Some("token".into()),
                    shown,
                    tokens: None,
                }
            })
            .collect()
    }

    /// 返回打出该角色时必须附带的字段，以及允许点选的席位。
    fn play_binding(&self, actor: &str, role: Role) -> (Vec<String>, Vec<String>) {
        let targets = match role {
            Role::Guard | Role::Priest | Role::Baron | Role::King => self.other_targets(actor),
            Role::Prince => self.prince_targets(actor),
            _ => Vec::new(),
        };
        let mut required = Vec::new();
        if role == Role::Prince || !targets.is_empty() {
            required.push("target_id".into());
            if role == Role::Guard {
                required.push("guess".into());
            }
        }
        (required, targets.into_iter().map(String::from).collect())
    }
}

fn pile_zone(id: &str, label: &str, count: u32, cards: Vec<TableCard>) -> TableZone {
    TableZone {
        id: id.into(),
        slot: TableSlot::Pile,
        label: label.into(),
        drops: None,
        tokens: None,
        when_field: None,
        count: Some(count),
        order_field: None,
        cards,
    }
}

fn center_zone(id: &str, label: &str, cards: Vec<TableCard>) -> TableZone {
    TableZone {
        id: id.into(),
        slot: TableSlot::Center,
        label: label.into(),
        drops: None,
        tokens: None,
        when_field: None,
        count: None,
        order_field: None,
        cards,
    }
}

fn role_card(role: Role, caption: Option<String>) -> TableCard {
    TableCard {
        instance_id: None,
        asset_id: role.asset_id().into(),
        alt: format!("{} {}", role.rank(), role.name()),
        caption,
        detail: Some(role.card_text().into()),
        detail_placement: Some(TableCardDetailPlacement::Overlay),
        face_down: false,
        pick: None,
    }
}

fn back_card(alt: &str) -> TableCard {
    TableCard {
        instance_id: None,
        asset_id: "back".into(),
        alt: alt.into(),
        caption: None,
        detail: None,
        detail_placement: None,
        face_down: true,
        pick: None,
    }
}

fn private_card_value(card: &Card) -> Value {
    json!({
        "card_id": card.id,
        "rank": card.role.rank(),
    })
}

fn secret_card_entry(label: &str, role: Role, prefix: &str) -> SecretEntry {
    SecretEntry {
        label: label.into(),
        content: format!("{prefix}{} {}", role.rank(), role.name()),
        asset_id: Some(role.asset_id().into()),
    }
}
