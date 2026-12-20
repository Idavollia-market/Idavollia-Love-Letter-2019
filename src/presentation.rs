//! 2019 版《情书》桌面增量演出脚本投影
//!
//! 职责：
//!   1. 仅从引擎按当前查看者权限裁剪后的 `step_events` 派生空间变换与状态原语。
//!   2. 严格区分授权查看者（本人手牌明面、祭祀查验明面、国王收牌与大臣整理）与旁观者（仅牌背或公开信息）。

use alloc::{format, string::String};
use plugin_sdk::{CueBuilder, PresentationBuilder, abi::*};

use super::{
    cards::Role,
    state::{Board, DISCARD_TOP_ANCHOR, LAST_PLAYED_ANCHOR, Stage},
};

fn tracked_card<'a>(events: &'a [GameEvent], place: &str) -> Option<&'a str> {
    events.iter().find_map(|event| {
        if event.event_type == "card_tracked" && event.payload["place"].as_str() == Some(place) {
            event.payload["card_id"].as_str()
        } else {
            None
        }
    })
}

/// 本人从上一帧的那张手牌飞出；其他人只看见从席位牌背飞向公开落点。
fn fly_card(
    asset_id: &str,
    label: Option<String>,
    card_id: Option<&str>,
    fallback_from: BoardAnchor,
    to: BoardAnchor,
    face: CardFace,
) -> CueBuilder {
    match card_id {
        Some(card_id) => CueBuilder::new(MotionKind::Move)
            .subject(MotionSubject::instance(
                card_id,
                Some(asset_id.into()),
                label,
            ))
            .from(BoardAnchor::instance(card_id))
            .to(to)
            .face(face),
        None => CueBuilder::new(MotionKind::Move)
            .subject(MotionSubject::asset(asset_id, label))
            .from(fallback_from)
            .to(to)
            .face(face),
    }
}

impl Board {
    /// 基于已裁剪的本步可见事件构造《情书》增量演出脚本。
    pub(super) fn presentation(
        &self,
        viewer: &ViewerContext,
        step_events: &[GameEvent],
    ) -> Option<Presentation> {
        if step_events.is_empty() {
            return None;
        }

        let viewer_id = viewer.viewer_id.as_str();
        let is_player = viewer.access == ViewerAccess::Player && self.has_seat(viewer_id);
        let can_see_private = viewer.access != ViewerAccess::Spectator;
        let last_seq = step_events.last().map_or(0, |event| event.seq);
        let mut builder = PresentationBuilder::new(format!("{last_seq}"));

        let has_round_started = step_events
            .iter()
            .any(|event| event.event_type == "round_started");
        let has_private_peek = can_see_private
            && step_events
                .iter()
                .any(|event| event.event_type == "priest_peek");
        let has_chancellor_drew = is_player
            && step_events
                .iter()
                .any(|event| event.event_type == "chancellor_drew");
        let has_chancellor_resolved = is_player
            && step_events
                .iter()
                .any(|event| event.event_type == "chancellor_resolved");
        let mut drew_active_player = false;
        let mut advanced_turn = false;

        let origin_of = |actor: &str| {
            if is_player && actor == viewer_id {
                BoardAnchor::zone("hand")
            } else {
                BoardAnchor::seat(actor)
            }
        };

        for event in step_events {
            match event.event_type.as_str() {
                "round_started" => {
                    let round_num = event.payload["round_num"].as_u64().unwrap_or(1);
                    let starter_id = event.payload["starter_id"].as_str().unwrap_or("");
                    let target_tokens = event.payload["target_tokens"]
                        .as_u64()
                        .unwrap_or(self.target_tokens as u64);
                    let detail = if starter_id.is_empty() {
                        format!("目标 {target_tokens} 枚钟情标记")
                    } else {
                        format!(
                            "先手：{} · 目标 {target_tokens} 枚钟情标记",
                            self.seat_name(starter_id)
                        )
                    };
                    builder
                        .push(
                            CueBuilder::new(MotionKind::Phase)
                                .title(format!("第 {round_num} 轮"))
                                .detail(detail),
                        )
                        .push(
                            CueBuilder::new(MotionKind::Shuffle)
                                .subject(MotionSubject::asset("back", Some("洗牌".into())))
                                .to(BoardAnchor::pile("deck")),
                        )
                        .next_group();

                    // 给全桌发放本轮起始手牌：本人走明面实例，其余席位走牌背。
                    let my_dealt = if is_player {
                        step_events.iter().find(|item| {
                            item.event_type == "card_dealt"
                                && item.actor_id.as_deref() == Some(viewer_id)
                        })
                    } else {
                        None
                    };
                    for seat in &self.seats {
                        if is_player
                            && seat.actor_id == viewer_id
                            && let Some(dealt) = my_dealt
                            && let Some(card_id) = dealt.payload["card_id"].as_str()
                        {
                            let role = dealt.payload["rank"]
                                .as_u64()
                                .and_then(|r| Role::from_rank(r as u8));
                            builder.push(
                                CueBuilder::new(MotionKind::Draw)
                                    .subject(MotionSubject::instance(
                                        card_id,
                                        role.map(|r| r.asset_id().into()),
                                        role.map(|r| format!("{}·{}", r.rank(), r.name())),
                                    ))
                                    .from(BoardAnchor::pile("deck"))
                                    .to(BoardAnchor::instance(card_id))
                                    .face(CardFace::Up),
                            );
                        } else {
                            builder.push(
                                CueBuilder::new(MotionKind::Draw)
                                    .subject(MotionSubject::asset("back", Some("发牌".into())))
                                    .from(BoardAnchor::pile("deck"))
                                    .to(BoardAnchor::seat(&seat.actor_id))
                                    .face(CardFace::Down),
                            );
                        }
                    }
                    builder.next_group();
                }
                "card_dealt" => {
                    if !has_round_started
                        && is_player
                        && event.actor_id.as_deref() == Some(viewer_id)
                        && let Some(card_id) = event.payload["card_id"].as_str()
                    {
                        let role = event.payload["rank"]
                            .as_u64()
                            .and_then(|r| Role::from_rank(r as u8));
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Draw)
                                    .subject(MotionSubject::instance(
                                        card_id,
                                        role.map(|r| r.asset_id().into()),
                                        role.map(|r| format!("{}·{}", r.rank(), r.name())),
                                    ))
                                    .from(BoardAnchor::pile("deck"))
                                    .to(BoardAnchor::instance(card_id))
                                    .face(CardFace::Up),
                            )
                            .next_group();
                    }
                }
                "card_played" => {
                    advanced_turn = true;
                    let actor = event.actor_id.as_deref().unwrap_or("");
                    let asset_id = event.payload["asset_id"].as_str().unwrap_or("back");
                    let rank = event.payload["rank"].as_u64().unwrap_or(0) as u8;
                    let name = event.payload["name"].as_str().unwrap_or("");
                    let label = if name.is_empty() {
                        None
                    } else {
                        Some(format!("{rank}·{name}"))
                    };

                    builder
                        .push(fly_card(
                            asset_id,
                            label,
                            tracked_card(step_events, "last_played"),
                            BoardAnchor::seat(actor),
                            BoardAnchor::instance(LAST_PLAYED_ANCHOR),
                            CardFace::Up,
                        ))
                        .next_group();

                    if rank == Role::Spy.rank() {
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Highlight).to(BoardAnchor::seat(actor)),
                            )
                            .push(
                                CueBuilder::new(MotionKind::Badge)
                                    .to(BoardAnchor::seat(actor))
                                    .result("间谍"),
                            )
                            .next_group();
                    } else if rank == Role::Guard.rank() {
                        if let Some(target) = event.payload["target_id"].as_str() {
                            builder.push(
                                CueBuilder::new(MotionKind::Highlight)
                                    .to(BoardAnchor::seat(target)),
                            );
                            if let (Some(guess_rank), Some(guess_name)) = (
                                event.payload["guess"].as_u64(),
                                event.payload["guess_name"].as_str(),
                            ) {
                                builder.push(
                                    CueBuilder::new(MotionKind::Float)
                                        .to(BoardAnchor::seat(target))
                                        .result(format!("声明 {guess_rank}·{guess_name}")),
                                );
                            }
                            builder.next_group();
                        }
                    } else if rank == Role::Priest.rank() {
                        if !has_private_peek
                            && let Some(target) = event.payload["target_id"].as_str()
                        {
                            // 非授权视角仅看见对方牌背抬起，严禁出现明面资源。
                            builder
                                .push(
                                    CueBuilder::new(MotionKind::Peek)
                                        .subject(MotionSubject::asset(
                                            "back",
                                            Some("查看手牌".into()),
                                        ))
                                        .to(BoardAnchor::seat(target))
                                        .face(CardFace::Down),
                                )
                                .next_group();
                        }
                    } else if rank == Role::Baron.rank() {
                        if let Some(target) = event.payload["target_id"].as_str() {
                            builder
                                .push(
                                    CueBuilder::new(MotionKind::Highlight)
                                        .to(BoardAnchor::seat(actor)),
                                )
                                .push(
                                    CueBuilder::new(MotionKind::Highlight)
                                        .to(BoardAnchor::seat(target)),
                                )
                                .push(
                                    CueBuilder::new(MotionKind::Float)
                                        .to(BoardAnchor::seat(actor))
                                        .result("秘密比点"),
                                )
                                .next_group();
                        }
                    } else if rank == Role::Handmaid.rank() {
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Highlight).to(BoardAnchor::seat(actor)),
                            )
                            .push(
                                CueBuilder::new(MotionKind::Badge)
                                    .to(BoardAnchor::seat(actor))
                                    .result("侍女保护"),
                            )
                            .next_group();
                    } else if rank == Role::Prince.rank() {
                        if let Some(target) = event.payload["target_id"].as_str() {
                            builder
                                .push(
                                    CueBuilder::new(MotionKind::Highlight)
                                        .to(BoardAnchor::seat(target)),
                                )
                                .next_group();
                        }
                    } else if rank == Role::Chancellor.rank() {
                        if self.stage == Stage::Chancellor
                            && !has_chancellor_drew
                            && !has_chancellor_resolved
                        {
                            builder
                                .push(
                                    CueBuilder::new(MotionKind::Draw)
                                        .subject(MotionSubject::stack_item(
                                            Some("back".into()),
                                            Some("大臣抽牌".into()),
                                            Some(2),
                                        ))
                                        .from(BoardAnchor::pile("deck"))
                                        .to(BoardAnchor::seat(actor))
                                        .face(CardFace::Down),
                                )
                                .next_group();
                        }
                    } else if rank == Role::Countess.rank() {
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Float)
                                    .to(BoardAnchor::seat(actor))
                                    .result("8·女伯爵"),
                            )
                            .next_group();
                    }
                }
                "priest_peek" if can_see_private => {
                    if let Some(target) = event.payload["target_id"].as_str()
                        && let Some(rank) = event.payload["rank"].as_u64()
                        && let Some(role) = Role::from_rank(rank as u8)
                    {
                        let label = format!("{}·{}", role.rank(), role.name());
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Peek)
                                    .subject(MotionSubject::asset(role.asset_id(), Some(label)))
                                    .to(BoardAnchor::seat(target))
                                    .face(CardFace::Up)
                                    .title("祭祀查验")
                                    .detail(format!(
                                        "{} 的手牌为 {}·{}",
                                        self.seat_name(target),
                                        role.rank(),
                                        role.name()
                                    ))
                                    .hold_ms(780),
                            )
                            .next_group()
                            .push(
                                CueBuilder::new(MotionKind::Deliver)
                                    .subject(MotionSubject::asset(
                                        role.asset_id(),
                                        Some("记入暗屉".into()),
                                    ))
                                    .from(BoardAnchor::seat(target))
                                    .to(BoardAnchor::slot("secret_drawer"))
                                    .face(CardFace::Up),
                            )
                            .next_group();
                    }
                }
                "baron_tie" => {
                    let actor = event.actor_id.as_deref().unwrap_or("");
                    builder
                        .push(
                            CueBuilder::new(MotionKind::Float)
                                .to(if actor.is_empty() {
                                    BoardAnchor::instance(LAST_PLAYED_ANCHOR)
                                } else {
                                    BoardAnchor::seat(actor)
                                })
                                .result("男爵平点"),
                        )
                        .next_group();
                }
                "card_discarded" => {
                    if let Some(target) = event.actor_id.as_deref()
                        && let Some(asset_id) = event.payload["asset_id"].as_str()
                    {
                        let rank = event.payload["rank"].as_u64();
                        let name = event.payload["name"].as_str();
                        let label = match (rank, name) {
                            (Some(r), Some(n)) => Some(format!("{r}·{n}")),
                            (_, Some(n)) => Some(String::from(n)),
                            _ => None,
                        };
                        builder
                            .push(fly_card(
                                asset_id,
                                label,
                                tracked_card(step_events, "discard"),
                                BoardAnchor::seat(target),
                                BoardAnchor::instance(DISCARD_TOP_ANCHOR),
                                CardFace::Up,
                            ))
                            .next_group();
                    }
                }
                "hands_swapped" => {
                    if let (Some(actor), Some(target)) = (
                        event.payload["actor_id"].as_str(),
                        event.payload["target_id"].as_str(),
                    ) {
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Swap)
                                    .subject(MotionSubject::asset("back", Some("交换手牌".into())))
                                    .from(BoardAnchor::seat(actor))
                                    .to(BoardAnchor::seat(target))
                                    .face(CardFace::Down),
                            )
                            .next_group();
                    }
                }
                "card_received" if is_player && event.actor_id.as_deref() == Some(viewer_id) => {
                    if let (Some(from), Some(card_id)) = (
                        event.payload["from"].as_str(),
                        event.payload["card_id"].as_str(),
                    ) {
                        let role = event.payload["rank"]
                            .as_u64()
                            .and_then(|r| Role::from_rank(r as u8));
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Deliver)
                                    .subject(MotionSubject::instance(
                                        card_id,
                                        role.map(|r| r.asset_id().into()),
                                        role.map(|r| format!("{}·{}", r.rank(), r.name())),
                                    ))
                                    .from(BoardAnchor::seat(from))
                                    .to(BoardAnchor::instance(card_id))
                                    .face(CardFace::Up),
                            )
                            .next_group();
                    }
                }
                "chancellor_drew" if is_player && event.actor_id.as_deref() == Some(viewer_id) => {
                    if let Some(cards) = event.payload["cards"].as_array() {
                        for item in cards {
                            let Some(card_id) = item["card_id"].as_str() else {
                                continue;
                            };
                            let role = item["rank"].as_u64().and_then(|r| Role::from_rank(r as u8));
                            builder.push(
                                CueBuilder::new(MotionKind::Draw)
                                    .subject(MotionSubject::instance(
                                        card_id,
                                        role.map(|r| r.asset_id().into()),
                                        role.map(|r| format!("{}·{}", r.rank(), r.name())),
                                    ))
                                    .from(BoardAnchor::pile("deck"))
                                    .to(BoardAnchor::instance(card_id))
                                    .face(CardFace::Up),
                            );
                        }
                        builder.next_group();
                    }
                }
                "chancellor_resolved"
                    if is_player && event.actor_id.as_deref() == Some(viewer_id) =>
                {
                    if let Some(kept_id) = event.payload["kept_card_id"].as_str() {
                        let role = event.payload["kept_rank"]
                            .as_u64()
                            .and_then(|r| Role::from_rank(r as u8));
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Draw)
                                    .subject(MotionSubject::instance(
                                        kept_id,
                                        role.map(|r| r.asset_id().into()),
                                        role.map(|r| format!("{}·{}", r.rank(), r.name())),
                                    ))
                                    .from(BoardAnchor::pile("deck"))
                                    .to(BoardAnchor::instance(kept_id))
                                    .face(CardFace::Up),
                            )
                            .next_group()
                            .push(
                                CueBuilder::new(MotionKind::Insert)
                                    .subject(MotionSubject::asset(
                                        "back",
                                        Some("置回牌库底".into()),
                                    ))
                                    .from(BoardAnchor::zone("hand"))
                                    .to(BoardAnchor::pile("deck"))
                                    .face(CardFace::Down)
                                    .index(0),
                            )
                            .next_group();
                    }
                }
                "chancellor_completed" => {
                    advanced_turn = true;
                    let actor = event.actor_id.as_deref().unwrap_or("");
                    let count = event.payload["returned_count"].as_u64().unwrap_or(2).min(2);
                    for index in 0..count {
                        builder.push(
                            CueBuilder::new(MotionKind::Insert)
                                .subject(MotionSubject::asset("back", Some("置回牌库底".into())))
                                .from(origin_of(actor))
                                .to(BoardAnchor::pile("deck"))
                                .face(CardFace::Down)
                                .index(index as u32),
                        );
                    }
                    builder.next_group();
                }
                "player_eliminated" => {
                    if let Some(target) = event.payload["target_id"].as_str() {
                        if let Some(revealed_asset) = event.payload["revealed_asset_id"].as_str() {
                            let label = match (
                                event.payload["revealed_rank"].as_u64(),
                                event.payload["revealed_name"].as_str(),
                            ) {
                                (Some(r), Some(n)) => Some(format!("{r}·{n}")),
                                (_, Some(n)) => Some(String::from(n)),
                                _ => None,
                            };
                            builder
                                .push(fly_card(
                                    revealed_asset,
                                    label,
                                    tracked_card(step_events, "discard"),
                                    BoardAnchor::seat(target),
                                    BoardAnchor::instance(DISCARD_TOP_ANCHOR),
                                    CardFace::Up,
                                ))
                                .next_group();
                        }
                        let reason_label = match event.payload["reason"].as_str() {
                            Some("guard_hit") => "守卫命中",
                            Some("baron_lost") => "男爵落败",
                            Some("princess_discarded") => "弃置公主",
                            Some("princess_played") => "打出公主",
                            _ => "出局",
                        };
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Eliminate)
                                    .to(BoardAnchor::seat(target))
                                    .result(reason_label),
                            )
                            .next_group();
                    }
                }
                "card_drawn" => {
                    let owner = event.actor_id.as_deref().unwrap_or("");
                    if owner == self.active_player {
                        drew_active_player = true;
                    }
                    let is_mine = is_player && owner == viewer_id;
                    let from_set_aside = event.payload["from_set_aside"].as_bool().unwrap_or(false);
                    if is_mine && let Some(card_id) = event.payload["card_id"].as_str() {
                        let role = event.payload["rank"]
                            .as_u64()
                            .and_then(|r| Role::from_rank(r as u8));
                        builder.push(
                            CueBuilder::new(MotionKind::Draw)
                                .subject(MotionSubject::instance(
                                    card_id,
                                    role.map(|r| r.asset_id().into()),
                                    role.map(|r| format!("{}·{}", r.rank(), r.name())),
                                ))
                                .from(BoardAnchor::pile("deck"))
                                .to(BoardAnchor::instance(card_id))
                                .face(CardFace::Up),
                        );
                        if from_set_aside {
                            builder.push(
                                CueBuilder::new(MotionKind::Float)
                                    .to(BoardAnchor::pile("deck"))
                                    .result("暗抽底牌"),
                            );
                        }
                    } else if !owner.is_empty() {
                        builder.push(
                            CueBuilder::new(MotionKind::Draw)
                                .subject(MotionSubject::asset("back", Some("抽牌".into())))
                                .from(BoardAnchor::pile("deck"))
                                .to(BoardAnchor::seat(owner))
                                .face(CardFace::Down),
                        );
                    }
                    builder.next_group();
                }
                "round_finished" => {
                    if let Some(showdown) = event.payload["showdown"].as_array()
                        && showdown.len() > 1
                    {
                        for entry in showdown {
                            if let (Some(actor_id), Some(asset_id)) =
                                (entry["actor_id"].as_str(), entry["asset_id"].as_str())
                            {
                                let label = match (entry["rank"].as_u64(), entry["name"].as_str()) {
                                    (Some(r), Some(n)) => Some(format!("{r}·{n}")),
                                    (_, Some(n)) => Some(String::from(n)),
                                    _ => None,
                                };
                                builder.push(
                                    CueBuilder::new(MotionKind::Flip)
                                        .subject(MotionSubject::asset(asset_id, label))
                                        .to(BoardAnchor::instance(format!("showdown:{actor_id}")))
                                        .face(CardFace::Up),
                                );
                            }
                        }
                        builder.next_group();
                    }

                    let mut celebrated = false;
                    if let Some(winners) = event.payload["round_winners"].as_array() {
                        for winner in winners.iter().filter_map(|v| v.as_str()) {
                            builder
                                .push(
                                    CueBuilder::new(MotionKind::Highlight)
                                        .to(BoardAnchor::seat(winner)),
                                )
                                .push(
                                    CueBuilder::new(MotionKind::Badge)
                                        .to(BoardAnchor::seat(winner))
                                        .result("+1 钟情"),
                                );
                            if let Some(total) = event.payload["tokens"][winner].as_i64() {
                                builder.push(
                                    CueBuilder::new(MotionKind::Count)
                                        .to(BoardAnchor::seat(winner))
                                        .count(total.saturating_sub(1), total),
                                );
                            }
                            celebrated = true;
                        }
                    }
                    if let Some(spy) = event.payload["spy_winner"].as_str() {
                        builder
                            .push(CueBuilder::new(MotionKind::Highlight).to(BoardAnchor::seat(spy)))
                            .push(
                                CueBuilder::new(MotionKind::Badge)
                                    .to(BoardAnchor::seat(spy))
                                    .result("+1 间谍"),
                            );
                        celebrated = true;
                    }
                    if celebrated {
                        builder.next_group();
                    }

                    if self.stage == Stage::MatchOver {
                        if let Some(victory) = self.victory() {
                            builder.push(
                                CueBuilder::new(MotionKind::Phase)
                                    .title("终局")
                                    .detail(&victory.summary),
                            );
                            if let Some(first_winner) = victory.winner_ids.first() {
                                builder.push(
                                    CueBuilder::new(MotionKind::Focus)
                                        .to(BoardAnchor::seat(first_winner))
                                        .title("最终胜者")
                                        .detail(&victory.summary),
                                );
                            }
                            builder.next_group();
                        }
                    } else {
                        let round_num = event.payload["round_num"].as_u64().unwrap_or(1);
                        let summary = event.payload["summary"].as_str().unwrap_or("本轮结算完成");
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Phase)
                                    .title(format!("第 {round_num} 轮结算"))
                                    .detail(summary),
                            )
                            .next_group();
                    }
                }
                _ => {}
            }
        }

        // 其他席位和旁观者不会收到个人 card_drawn 事件，在常规切回合时补一条公开牌背抽牌提示。
        if (advanced_turn || has_round_started)
            && self.stage == Stage::Play
            && !drew_active_player
            && !self.active_player.is_empty()
        {
            builder
                .push(
                    CueBuilder::new(MotionKind::Draw)
                        .subject(MotionSubject::asset("back", Some("抽牌".into())))
                        .from(BoardAnchor::pile("deck"))
                        .to(BoardAnchor::seat(&self.active_player))
                        .face(CardFace::Down),
                )
                .next_group();
        }

        if (advanced_turn || has_round_started)
            && let Some(speaker) = self.active_speaker()
        {
            builder
                .next_group()
                .push(CueBuilder::new(MotionKind::Speaker).to(BoardAnchor::seat(speaker)));
        }

        builder.build()
    }
}
