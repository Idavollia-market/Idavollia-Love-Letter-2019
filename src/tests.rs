//! 2019 版《情书》规则、隔离与模拟测试
//!
//! 职责：
//!   1. 覆盖全部 10 种角色牌、女伯爵约束、侍女保护、大臣放回顺序与手牌平点结算。
//!   2. 断言其他席位视图与事件中不泄露手牌编号、暗置牌编号与剩余牌库。
//!   3. 验证固定种子确定性、出牌零随机数消耗、兜底策略以及两人/四人多局完局。

use alloc::{
    collections::{BTreeMap, BTreeSet},
    format,
    string::String,
    vec,
    vec::Vec,
};
use plugin_sdk::{AtpPlugin, PluginRng, abi::*};
use serde_json::{Value, json};

use crate::{
    LoveLetter2019,
    cards::{Card, Role},
    state::{Board, DiscardReason, DiscardRecord, Stage},
};

/// 确定性 SplitMix64 伪随机源，供原生单元测试复现洗牌与先手。
struct Seeded(u64);

impl PluginRng for Seeded {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

/// 禁止消耗随机数的哨兵随机源，用于证明出牌与大臣整理不触发随机调用。
struct PanicRng;

impl PluginRng for PanicRng {
    fn next_u64(&mut self) -> u64 {
        panic!("打出牌或整理手牌阶段不得消耗随机数");
    }
}

fn make_players(count: u32) -> Vec<RoomPlayer> {
    (1..=count)
        .map(|seat_no| RoomPlayer {
            id: format!("p{seat_no}"),
            seat_no,
            player_type: PlayerType::Ai,
            display_name: format!("{seat_no}号"),
        })
        .collect()
}

fn init(count: u32, seed: u64) -> (PluginState, Vec<NewEvent>, Seeded) {
    let mut rng = Seeded(seed);
    let out = LoveLetter2019
        .init_game(
            InitGameInput {
                room_id: "love-test".into(),
                config: json!({}),
                players: make_players(count),
                rng_seed: seed,
            },
            &mut rng,
        )
        .expect("开局成功");
    (out.state, out.events, rng)
}

fn action(kind: &str, payload: Value) -> GameAction {
    GameAction {
        action_type: kind.into(),
        payload,
        client_req_id: None,
        expected_phase_seq: None,
    }
}

fn viewer(id: &str, access: ViewerAccess) -> ViewerContext {
    ViewerContext {
        viewer_id: id.into(),
        role_id: (access == ViewerAccess::Player).then(|| "player".into()),
        team_id: None,
        access,
    }
}

fn view(state: &PluginState, id: &str, access: ViewerAccess) -> ProjectedView {
    LoveLetter2019
        .project_view(ProjectViewInput {
            state: state.clone(),
            viewer: viewer(id, access),
        })
        .expect("投影成功")
}

fn validate(state: &PluginState, actor: &str, kind: &str, payload: Value) -> ValidationResult {
    LoveLetter2019
        .validate_action(ValidateActionInput {
            state: state.data.clone(),
            actor_id: actor.into(),
            action: action(kind, payload),
        })
        .expect("校验调用成功")
}

fn apply_no_rng(state: &PluginState, actor: &str, kind: &str, payload: Value) -> ApplyActionOutput {
    LoveLetter2019
        .apply_action(
            ApplyActionInput {
                state: state.clone(),
                actor_id: actor.into(),
                action: action(kind, payload),
            },
            &mut PanicRng,
        )
        .expect("无随机数执行动作成功")
}

fn card(id: &str, role: Role) -> Card {
    Card {
        id: id.into(),
        role,
    }
}

/// 构造完全可控的牌局状态，供专项规则测试使用。
fn custom_state(board: &Board) -> PluginState {
    let identities: BTreeMap<_, _> = board
        .seats
        .iter()
        .map(|seat| {
            (
                seat.actor_id.clone(),
                PlayerIdentity {
                    role_id: Some("player".into()),
                    team_id: None,
                },
            )
        })
        .collect();
    PluginState {
        phase: board.phase(),
        data: board.encode().expect("编码状态"),
        identities,
    }
}

/// 建立一个基础四人局可控状态。
fn base_board(count: u32) -> Board {
    let seats: Vec<PlayerSeatView> = make_players(count)
        .into_iter()
        .map(|p| PlayerSeatView {
            actor_id: p.id,
            seat_no: p.seat_no,
            display_name: p.display_name,
        })
        .collect();
    let tokens = seats.iter().map(|s| (s.actor_id.clone(), 0)).collect();
    let alive: BTreeSet<String> = seats.iter().map(|s| s.actor_id.clone()).collect();
    let hands = seats
        .iter()
        .map(|s| (s.actor_id.clone(), Vec::new()))
        .collect();
    Board {
        room_id: "custom-room".into(),
        target_tokens: Board::target_tokens_for(seats.len()),
        seats,
        tokens,
        round: 1,
        turn: 1,
        stage: Stage::Play,
        active_player: "p1".into(),
        deck: vec![
            card("r1-d1-1守卫", Role::Guard),
            card("r1-d2-2祭祀", Role::Priest),
            card("r1-d3-3男爵", Role::Baron),
            card("r1-d4-4侍女", Role::Handmaid),
        ],
        set_aside: Some(card("r1-sa-8女伯爵", Role::Countess)),
        hands,
        alive,
        protected: BTreeSet::new(),
        spy_played: BTreeSet::new(),
        discards: Vec::new(),
        priest_peeks: BTreeMap::new(),
        last_played: None,
        last_public_note: "第 1 轮开始".into(),
        round_outcome: None,
        next_starter: None,
    }
}

fn event_visible_to(event: &NewEvent, actor: &str, access: ViewerAccess) -> bool {
    match &event.visibility {
        VisibilityScope::Public => true,
        VisibilityScope::GmOnly => access == ViewerAccess::GameMaster,
        VisibilityScope::Players { targets } => {
            matches!(access, ViewerAccess::Player | ViewerAccess::GameMaster)
                && targets.iter().any(|id| id == actor)
        }
        VisibilityScope::Roles { .. } | VisibilityScope::Teams { .. } => false,
    }
}

/// 严格断言任何其他席位与普通观众的视图及可见事件中，均不出现他人手牌编号、暗置牌编号和剩余牌库编号。
fn assert_no_secret_leaks(state: &PluginState, events: &[NewEvent]) {
    for ev in events {
        if ev.visibility == VisibilityScope::Public {
            let text = ev.payload["summary"].as_str().expect("每条公开事件都有中文日志");
            assert!(text.chars().any(|c| ('一'..='龥').contains(&c)), "{text}");
        } else {
            assert!(ev.payload.get("content").is_none(), "私有事件不能进入聊天日志");
        }
    }
    let board = Board::decode(state.data.clone()).expect("解码状态");
    let set_aside_id = board.set_aside.as_ref().map(|c| c.id.as_str());
    let deck_ids: Vec<&str> = board.deck.iter().map(|c| c.id.as_str()).collect();

    for seat in &board.seats {
        let me = seat.actor_id.as_str();
        let my_view = view(state, me, ViewerAccess::Player);
        assert!(
            LoveLetter2019
                .query_agent_context(QueryAgentContextInput {
                    state: state.clone(),
                    viewer: viewer(me, ViewerAccess::Player),
                    query: AgentQuery::Describe,
                })
                .unwrap()
                .is_none()
        );
        let my_view_json = serde_json::to_string(&my_view).expect("序列化视图");
        let my_public_json = serde_json::to_string(&my_view.public_state).expect("序列化公开态");
        let my_events_json = serde_json::to_string(
            &events
                .iter()
                .filter(|e| event_visible_to(e, me, ViewerAccess::Player))
                .collect::<Vec<_>>(),
        )
        .expect("序列化事件");

        // 任何人的公开态都不得出现自己的手牌编号。
        for mine in board.hands.get(me).into_iter().flatten() {
            assert!(
                !my_public_json.contains(&mine.id),
                "公开态泄露了 {me} 的手牌编号 {}",
                mine.id
            );
        }

        // 其他人的手牌编号不得出现在我的视图和可见事件里。
        for (other, cards) in &board.hands {
            if other == me {
                continue;
            }
            for c in cards {
                assert!(
                    !my_view_json.contains(&c.id),
                    "{me} 的视图泄露了 {other} 的手牌编号 {}",
                    c.id
                );
                assert!(
                    !my_events_json.contains(&c.id),
                    "{me} 收到的事件泄露了 {other} 的手牌编号 {}",
                    c.id
                );
            }
        }

        // 暗置牌编号不得出现在任何玩家的视图或可见事件中。
        if let Some(sa) = set_aside_id {
            assert!(!my_view_json.contains(sa), "{me} 的视图泄露了暗置牌 {sa}");
            assert!(
                !my_events_json.contains(sa),
                "{me} 收到的事件泄露了暗置牌 {sa}"
            );
        }

        // 剩余牌库编号不得出现在任何玩家的视图或可见事件中（除非刚刚本人用大臣放回导致个人事件里有记录，仅检查当前视图）。
        for deck_id in &deck_ids {
            assert!(
                !my_view_json.contains(deck_id),
                "{me} 的视图泄露了剩余牌库 {deck_id}"
            );
        }
    }

    // 普通观众不得看到任何手牌编号、暗置牌编号或剩余牌库编号，且私有状态为空。
    let spec_view = view(state, "spectator", ViewerAccess::Spectator);
    assert_eq!(spec_view.private_state, json!({}));
    assert!(spec_view.allowed_actions.is_empty());
    let spec_json = serde_json::to_string(&spec_view).expect("序列化观众视图");
    let public_events_json = serde_json::to_string(
        &events
            .iter()
            .filter(|e| event_visible_to(e, "spectator", ViewerAccess::Spectator))
            .collect::<Vec<_>>(),
    )
    .expect("序列化公共事件");

    for cards in board.hands.values() {
        for c in cards {
            assert!(!spec_json.contains(&c.id));
            assert!(!public_events_json.contains(&c.id));
        }
    }
    if let Some(sa) = set_aside_id {
        assert!(!spec_json.contains(sa));
        assert!(!public_events_json.contains(sa));
    }
    for deck_id in &deck_ids {
        assert!(!spec_json.contains(deck_id));
        assert!(!public_events_json.contains(deck_id));
    }
}

#[test]
fn deterministic_seed_deals_one_hidden_card_and_uses_the_teaching_targets() {
    let (s1, e1, rng1) = init(2, 42);
    let (s2, e2, rng2) = init(2, 42);
    assert_eq!(s1, s2);
    assert_eq!(e1, e2);
    assert_eq!(rng1.0, rng2.0);
    assert_no_secret_leaks(&s1, &e1);

    let board = Board::decode(s1.data.clone()).unwrap();
    assert_eq!(board.target_tokens, 6);
    assert!(board.set_aside.is_some());
    // 21 - 1(暗置) - 2(初始手牌) - 1(先手抽牌) = 17
    assert_eq!(board.deck.len(), 17);
    assert_eq!(board.hands[&board.active_player].len(), 2);

    let v = view(&s1, "p1", ViewerAccess::Player);
    assert!(table_zone(&v, "face_up").is_none());
    assert!(table_zone(&v, "hand").is_some());

    // 教学页目标标记数：2人6、3人5、4人4、5人3、6人3
    for (n, target) in [(2, 6), (3, 5), (4, 4), (5, 3), (6, 3)] {
        let (st, ev, _) = init(n, 7);
        let b = Board::decode(st.data.clone()).unwrap();
        assert_eq!(b.target_tokens, target);
        assert_no_secret_leaks(&st, &ev);
    }
}

#[test]
fn guard_hit_eliminates_target_and_rejects_guessing_guard() {
    let mut board = base_board(4);
    board.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-1守卫", Role::Guard),
            card("r1-02-4侍女", Role::Handmaid),
        ],
    );
    board
        .hands
        .insert("p2".into(), vec![card("r1-03-5王子", Role::Prince)]);
    board
        .hands
        .insert("p3".into(), vec![card("r1-04-3男爵", Role::Baron)]);
    board
        .hands
        .insert("p4".into(), vec![card("r1-05-2祭祀", Role::Priest)]);
    let state = custom_state(&board);

    // 守卫不能声明 1·守卫
    let invalid = validate(
        &state,
        "p1",
        "play",
        json!({"card_id": "r1-01-1守卫", "target_id": "p2", "guess": 1}),
    );
    assert!(matches!(
        invalid,
        ValidationResult::Invalid { code, .. } if code == "guard_cannot_guess_guard"
    ));

    // 超时兜底只对当前持麦玩家生效：优先低点合法牌（1·守卫）、声明 2·祭祀、目标取下一存活席位
    assert!(
        LoveLetter2019
            .get_fallback_action(FallbackActionInput {
                state: state.clone(),
                actor_id: "p2".into(),
            })
            .unwrap()
            .is_none()
    );
    let fb = LoveLetter2019
        .get_fallback_action(FallbackActionInput {
            state: state.clone(),
            actor_id: "p1".into(),
        })
        .unwrap()
        .unwrap();
    assert_eq!(fb.action_type, "play");
    assert_eq!(
        fb.payload,
        json!({"card_id": "r1-01-1守卫", "target_id": "p2", "guess": 2})
    );

    // 守卫猜中 p2 手持 5·王子
    let out = apply_no_rng(
        &state,
        "p1",
        "play",
        json!({"card_id": "r1-01-1守卫", "target_id": "p2", "guess": 5}),
    );
    assert!(out.reenter_phase);
    assert_no_secret_leaks(&out.state, &out.events);

    let next = Board::decode(out.state.data.clone()).unwrap();
    assert!(!next.alive.contains("p2"));
    assert!(next.hands["p2"].is_empty());
    assert_eq!(next.active_player, "p3");
    assert!(
        next.discards
            .iter()
            .any(|r| r.actor_id == "p2" && r.role == Role::Prince)
    );
    let v3 = view(&out.state, "p3", ViewerAccess::Player);
    let alive: Vec<&str> = v3.public_state["alive_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(alive, vec!["p1", "p3", "p4"]);
    assert!(
        v3.public_state["summary"]
            .as_str()
            .unwrap()
            .contains("命中")
    );
}

#[test]
fn priest_peek_is_private_and_uses_printed_name() {
    let mut board = base_board(3);
    board.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-2祭祀", Role::Priest),
            card("r1-02-0间谍", Role::Spy),
        ],
    );
    board
        .hands
        .insert("p2".into(), vec![card("r1-03-7国王", Role::King)]);
    board
        .hands
        .insert("p3".into(), vec![card("r1-04-4侍女", Role::Handmaid)]);
    let state = custom_state(&board);

    let out = apply_no_rng(
        &state,
        "p1",
        "play",
        json!({"card_id": "r1-01-2祭祀", "target_id": "p2"}),
    );
    assert_no_secret_leaks(&out.state, &out.events);

    // 公开事件中不得出现 7 或 国王
    for ev in &out.events {
        if ev.visibility == VisibilityScope::Public {
            let txt = serde_json::to_string(&ev.payload).unwrap();
            assert!(!txt.contains("国王") && !txt.contains("king"));
        }
    }

    // 祭祀私有视图与秘密抽屉中可见查验结果；其他席位不可见
    let v1 = view(&out.state, "p1", ViewerAccess::Player);
    assert_eq!(v1.private_state["priest_peeks"][0]["target_id"], "p2");
    assert_eq!(v1.private_state["priest_peeks"][0]["rank"], 7);
    let drawer = v1
        .ui_directives
        .iter()
        .find_map(|d| match d {
            UiDirective::SecretDrawer {
                entries,
                press_to_reveal,
            } => Some((entries, *press_to_reveal)),
            _ => None,
        })
        .expect("含私密抽屉");
    assert!(drawer.1);
    assert_eq!(drawer.0.len(), 1);
    assert!(drawer.0[0].label.contains("祭祀查验") && drawer.0[0].content.contains("7 国王"));
    assert_eq!(drawer.0[0].asset_id.as_deref(), Some("king"));
    for access in [
        ViewerAccess::GameMaster,
        ViewerAccess::AuthorizedSpectator,
        ViewerAccess::AuthorizedReplay,
    ] {
        let god = view(&out.state, "p2", access);
        assert!(god.allowed_actions.is_empty());
        assert!(!table_assets(&god).contains(&"king"));
        assert!(god.ui_directives.iter().any(|directive| matches!(directive, UiDirective::SecretDrawer { entries, press_to_reveal: false }
            if entries.iter().any(|entry| entry.label == "本轮暗置牌" && entry.asset_id.as_deref() == Some("countess"))
                && entries.iter().any(|entry| entry.label.ends_with("手牌") && entry.asset_id.as_deref() == Some("king")))));
    }

    let v2 = view(&out.state, "p2", ViewerAccess::Player);
    assert!(v2.private_state.get("priest_peeks").is_none());
    let v3 = view(&out.state, "p3", ViewerAccess::Player);
    assert!(v3.private_state.get("priest_peeks").is_none());
}

#[test]
fn baron_tie_keeps_both_alive_without_revealing_cards() {
    let mut board = base_board(3);
    board.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-3男爵", Role::Baron),
            card("r1-02-5王子", Role::Prince),
        ],
    );
    board
        .hands
        .insert("p2".into(), vec![card("r1-03-5王子", Role::Prince)]);
    board
        .hands
        .insert("p3".into(), vec![card("r1-04-1守卫", Role::Guard)]);
    let state = custom_state(&board);

    let out = apply_no_rng(
        &state,
        "p1",
        "play",
        json!({"card_id": "r1-01-3男爵", "target_id": "p2"}),
    );
    assert_no_secret_leaks(&out.state, &out.events);

    let next = Board::decode(out.state.data.clone()).unwrap();
    assert!(next.alive.contains("p1"));
    assert!(next.alive.contains("p2"));
    assert_eq!(next.hands["p1"].len(), 1);
    // 平点后轮到 p2，p2 抽 1 张进入出牌阶段，因此手牌为 2 张。
    assert_eq!(next.active_player, "p2");
    assert_eq!(next.hands["p2"].len(), 2);
    assert_eq!(next.discards.len(), 1); // 只有打出的男爵，双方手牌未公开

    let v3 = view(&out.state, "p3", ViewerAccess::Player);
    let pub_text = serde_json::to_string(&v3.public_state).unwrap();
    assert!(!pub_text.contains("王子") && !pub_text.contains("prince"));
    assert!(pub_text.contains("平点"));
}

#[test]
fn countess_rule_rejects_king_and_prince_in_validate_action() {
    for royal in [Role::King, Role::Prince] {
        let mut board = base_board(3);
        let royal_id = format!("r1-02-{}{}", royal.rank(), royal.name());
        board.hands.insert(
            "p1".into(),
            vec![
                card("r1-01-8女伯爵", Role::Countess),
                card(&royal_id, royal),
            ],
        );
        board
            .hands
            .insert("p2".into(), vec![card("r1-03-1守卫", Role::Guard)]);
        board
            .hands
            .insert("p3".into(), vec![card("r1-04-2祭祀", Role::Priest)]);
        let state = custom_state(&board);

        let res = validate(
            &state,
            "p1",
            "play",
            json!({"card_id": royal_id, "target_id": "p2"}),
        );
        match res {
            ValidationResult::Invalid {
                code,
                message,
                hint,
            } => {
                assert_eq!(code, "countess_required");
                assert!(message.contains("必须打出女伯爵"));
                assert!(hint.unwrap_or_default().contains("必须打出女伯爵"));
            }
            ValidationResult::Valid => panic!("持有女伯爵与国王/王子时不得打出国王/王子"),
        }

        assert_eq!(
            validate(&state, "p1", "play", json!({"card_id": "r1-01-8女伯爵"})),
            ValidationResult::Valid
        );
        // 兜底也必须打出女伯爵
        let fb = LoveLetter2019
            .get_fallback_action(FallbackActionInput {
                state: state.clone(),
                actor_id: "p1".into(),
            })
            .unwrap()
            .unwrap();
        assert_eq!(fb.action_type, "play");
        assert_eq!(fb.payload, json!({"card_id": "r1-01-8女伯爵"}));
    }
}

#[test]
fn handmaid_protects_until_next_turn_and_prince_can_target_self() {
    let mut board = base_board(2);
    board.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-4侍女", Role::Handmaid),
            card("r1-02-3男爵", Role::Baron),
        ],
    );
    board
        .hands
        .insert("p2".into(), vec![card("r1-03-5王子", Role::Prince)]);
    board.deck = vec![
        card("r1-04-1守卫", Role::Guard),
        card("r1-05-2祭祀", Role::Priest),
        card("r1-06-6大臣", Role::Chancellor),
    ];
    let state = custom_state(&board);

    // p1 打出侍女，获得保护，轮到 p2（p2 抽到 1·守卫）
    let out = apply_no_rng(&state, "p1", "play", json!({"card_id": "r1-01-4侍女"}));
    assert_no_secret_leaks(&out.state, &out.events);
    let spectator = view(&out.state, "spectator", ViewerAccess::Spectator);
    assert_schema_1_3_layout(&spectator);
    let (seats, _, _) = table_scene(&spectator);
    assert!(seats.iter().any(|seat| {
        seat.actor_id == "p1"
            && seat
                .badges
                .iter()
                .any(|badge| badge.label == "侍女" && badge.tone == BadgeTone::Success)
    }));

    // 公共表单仍能选择自己，但逐牌约束仅允许王子这样做。
    let player = view(&out.state, "p2", ViewerAccess::Player);
    let schema = &player.allowed_actions[0].payload_schema;
    let branches = schema["oneOf"].as_array().unwrap();
    let guard = branches
        .iter()
        .find(|branch| branch["properties"]["card_id"]["const"] == "r1-04-1守卫")
        .unwrap();
    let prince = branches
        .iter()
        .find(|branch| branch["properties"]["card_id"]["const"] == "r1-03-5王子")
        .unwrap();
    assert_eq!(guard["properties"]["target_id"]["type"], "null");
    assert_eq!(guard["properties"]["guess"]["type"], "null");
    assert_eq!(
        prince["properties"]["target_id"]["oneOf"],
        json!([{"const": "p2", "title": "2号"}])
    );
    assert_eq!(prince["required"], json!(["card_id", "target_id"]));

    // p2 不能以受侍女保护的 p1 为守卫或王子目标
    let bad_guard = validate(
        &out.state,
        "p2",
        "play",
        json!({"card_id": "r1-04-1守卫", "target_id": "p1", "guess": 3}),
    );
    assert!(matches!(bad_guard, ValidationResult::Invalid { .. }));

    let bad_prince = validate(
        &out.state,
        "p2",
        "play",
        json!({"card_id": "r1-03-5王子", "target_id": "p1"}),
    );
    assert!(matches!(
        bad_prince,
        ValidationResult::Invalid { code, .. } if code == "target_protected"
    ));

    // 但 p2 可以用王子指定自己，或无目标打出守卫
    assert_eq!(
        validate(&out.state, "p2", "play", json!({"card_id": "r1-04-1守卫"})),
        ValidationResult::Valid
    );
    let out2 = apply_no_rng(
        &out.state,
        "p2",
        "play",
        json!({"card_id": "r1-03-5王子", "target_id": "p2"}),
    );
    assert_no_secret_leaks(&out2.state, &out2.events);

    // 轮回 p1 时，p1 的侍女保护自动解除
    let after = Board::decode(out2.state.data.clone()).unwrap();
    assert_eq!(after.active_player, "p1");
    assert!(!after.protected.contains("p1"));
}

#[test]
fn prince_discarding_princess_eliminates_and_empty_deck_draws_set_aside() {
    // 场景 A：王子迫使对手弃掉公主，对手立即出局
    let mut board = base_board(3);
    board.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-5王子", Role::Prince),
            card("r1-02-1守卫", Role::Guard),
        ],
    );
    board
        .hands
        .insert("p2".into(), vec![card("r1-03-9公主", Role::Princess)]);
    board
        .hands
        .insert("p3".into(), vec![card("r1-04-2祭祀", Role::Priest)]);
    let state = custom_state(&board);

    let out = apply_no_rng(
        &state,
        "p1",
        "play",
        json!({"card_id": "r1-01-5王子", "target_id": "p2"}),
    );
    assert_no_secret_leaks(&out.state, &out.events);
    let after = Board::decode(out.state.data.clone()).unwrap();
    assert!(!after.alive.contains("p2"));
    assert!(after.hands["p2"].is_empty());

    // 场景 B：牌库已空时，王子弃掉非公主，必须将暗置牌秘密交给目标玩家，且不提前公开
    let mut board2 = base_board(3);
    board2.deck.clear();
    board2.set_aside = Some(card("r1-sa-7国王", Role::King));
    board2.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-5王子", Role::Prince),
            card("r1-02-4侍女", Role::Handmaid),
        ],
    );
    board2
        .hands
        .insert("p2".into(), vec![card("r1-03-2祭祀", Role::Priest)]);
    board2
        .hands
        .insert("p3".into(), vec![card("r1-04-3男爵", Role::Baron)]);
    let state2 = custom_state(&board2);

    let out2 = apply_no_rng(
        &state2,
        "p1",
        "play",
        json!({"card_id": "r1-01-5王子", "target_id": "p2"}),
    );
    let after2 = Board::decode(out2.state.data.clone()).unwrap();
    assert!(after2.set_aside.is_none());
    // 拿到暗置的 7·国王 后牌库已空结算本轮，p2 凭 7·国王 赢得本轮！
    assert_eq!(after2.stage, Stage::RoundResult);
    assert_eq!(after2.tokens["p2"], 1);
    assert_eq!(after2.hands["p2"][0].id, "r1-sa-7国王");
    // 暗置牌编号仍不得出现在公开事件里
    for ev in &out2.events {
        if ev.visibility == VisibilityScope::Public {
            assert!(
                !serde_json::to_string(&ev.payload)
                    .unwrap()
                    .contains("r1-sa-7国王")
            );
        }
    }
}

#[test]
fn chancellor_bottom_order_and_short_deck_edges() {
    let mut board = base_board(3);
    board.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-6大臣", Role::Chancellor),
            card("r1-02-1守卫", Role::Guard),
        ],
    );
    board
        .hands
        .insert("p2".into(), vec![card("r1-03-4侍女", Role::Handmaid)]);
    board
        .hands
        .insert("p3".into(), vec![card("r1-04-4侍女", Role::Handmaid)]);
    board.deck = vec![
        card("r1-05-7国王", Role::King),
        card("r1-06-2祭祀", Role::Priest),
        card("r1-07-0间谍", Role::Spy),
    ];
    let state = custom_state(&board);

    let out = apply_no_rng(&state, "p1", "play", json!({"card_id": "r1-01-6大臣"}));
    assert_eq!(out.state.phase.name, "chancellor");
    assert_no_secret_leaks(&out.state, &out.events);

    // 只有 p1 能看到 3 张牌且有 keep 动作
    let v1 = view(&out.state, "p1", ViewerAccess::Player);
    assert_eq!(v1.private_state["hand"].as_array().unwrap().len(), 3);
    assert_eq!(v1.allowed_actions[0].action_type, "keep");
    let keep = &v1.allowed_actions[0].payload_schema["oneOf"][0];
    assert_eq!(keep["properties"]["card_id"]["const"], "r1-05-7国王");
    assert_eq!(
        keep["properties"]["bottom"]["enum"],
        json!([
            ["r1-02-1守卫", "r1-06-2祭祀"],
            ["r1-06-2祭祀", "r1-02-1守卫"]
        ])
    );
    let v2 = view(&out.state, "p2", ViewerAccess::Player);
    assert!(v2.allowed_actions.is_empty());

    // 兜底测试：大臣保留点数最高（7·国王），其余两张按原顺序 [1·守卫, 2·祭祀] 放回牌库底
    let fb = LoveLetter2019
        .get_fallback_action(FallbackActionInput {
            state: out.state.clone(),
            actor_id: "p1".into(),
        })
        .unwrap()
        .unwrap();
    assert_eq!(fb.action_type, "keep");
    assert_eq!(
        fb.payload,
        json!({
            "card_id": "r1-05-7国王",
            "bottom": ["r1-02-1守卫", "r1-06-2祭祀"],
        })
    );

    // 手动提交相反顺序：[2·祭祀, 1·守卫] 放回牌库底，验证牌库底精确顺序
    let out2 = apply_no_rng(
        &out.state,
        "p1",
        "keep",
        json!({
            "card_id": "r1-05-7国王",
            "bottom": ["r1-06-2祭祀", "r1-02-1守卫"],
        }),
    );
    assert_no_secret_leaks(&out2.state, &out2.events);
    let after = Board::decode(out2.state.data.clone()).unwrap();
    // 原剩 1 张 [0·间谍] 被 p2 抽走，此时牌库顶到低应精确为 [2·祭祀, 1·守卫]
    assert_eq!(after.stage, Stage::Play);
    assert_eq!(after.active_player, "p2");
    assert_eq!(after.hands["p1"][0].id, "r1-05-7国王");
    let deck_ids: Vec<&str> = after.deck.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(deck_ids, vec!["r1-06-2祭祀", "r1-02-1守卫"]);

    // 边界：牌库仅余 1 张时，不进入 chancellor 整理阶段
    let mut short = base_board(2);
    short.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-6大臣", Role::Chancellor),
            card("r1-02-1守卫", Role::Guard),
        ],
    );
    short
        .hands
        .insert("p2".into(), vec![card("r1-03-4侍女", Role::Handmaid)]);
    short.deck = vec![card("r1-04-7国王", Role::King)];
    let short_out = apply_no_rng(
        &custom_state(&short),
        "p1",
        "play",
        json!({"card_id": "r1-01-6大臣"}),
    );
    assert_eq!(short_out.state.phase.name, "play");
    let short_board = Board::decode(short_out.state.data).unwrap();
    assert_eq!(short_board.hands["p1"][0].role, Role::King);
    assert_eq!(short_board.active_player, "p2");
    assert!(short_board.deck.is_empty()); // 放回的 1·守卫 立即被 p2 抽走

    // 边界：牌库已空时，不进入 chancellor 整理阶段且直接结算本轮
    let mut empty = base_board(2);
    empty.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-6大臣", Role::Chancellor),
            card("r1-02-7国王", Role::King),
        ],
    );
    empty
        .hands
        .insert("p2".into(), vec![card("r1-03-4侍女", Role::Handmaid)]);
    empty.deck.clear();
    let empty_out = apply_no_rng(
        &custom_state(&empty),
        "p1",
        "play",
        json!({"card_id": "r1-01-6大臣"}),
    );
    assert_eq!(empty_out.state.phase.name, "round_result");
}

#[test]
fn spy_bonus_stacks_with_winner_and_cancels_when_shared() {
    // 场景 A：只有 p1 打出过间谍且本轮未出局，同时赢得本轮，叠加获 2 枚标记
    let mut board = base_board(2);
    board.deck.clear();
    board.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-0间谍", Role::Spy),
            card("r1-02-8女伯爵", Role::Countess),
        ],
    );
    board
        .hands
        .insert("p2".into(), vec![card("r1-03-4侍女", Role::Handmaid)]);
    let out = apply_no_rng(
        &custom_state(&board),
        "p1",
        "play",
        json!({"card_id": "r1-01-0间谍"}),
    );
    let after = Board::decode(out.state.data.clone()).unwrap();
    assert_eq!(after.stage, Stage::RoundResult);
    assert_eq!(after.tokens["p1"], 2);
    assert_eq!(after.tokens["p2"], 0);

    // 场景 B：两人都处理过间谍，无人获间谍标记
    let mut board2 = base_board(2);
    board2.deck.clear();
    board2.spy_played.insert("p2".into());
    board2.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-0间谍", Role::Spy),
            card("r1-02-8女伯爵", Role::Countess),
        ],
    );
    board2
        .hands
        .insert("p2".into(), vec![card("r1-03-4侍女", Role::Handmaid)]);
    let out2 = apply_no_rng(
        &custom_state(&board2),
        "p1",
        "play",
        json!({"card_id": "r1-01-0间谍"}),
    );
    let after2 = Board::decode(out2.state.data.clone()).unwrap();
    assert_eq!(after2.tokens["p1"], 1);
    assert_eq!(after2.tokens["p2"], 0);
}

#[test]
fn showdown_tie_awards_both_even_when_discard_sums_differ() {
    // 双方手牌都是 4·侍女。p2 已弃过国王，弃牌点数更高，仍然各得 1 枚。
    let mut board = base_board(2);
    board.deck.clear();
    board.discards.push(DiscardRecord {
        seq: 1,
        actor_id: "p2".into(),
        role: Role::King,
        reason: DiscardReason::Played,
        detail: "2号打出 7·国王".into(),
    });
    board.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-4侍女", Role::Handmaid),
            card("r1-02-4侍女", Role::Handmaid),
        ],
    );
    board
        .hands
        .insert("p2".into(), vec![card("r1-03-4侍女", Role::Handmaid)]);
    let out = apply_no_rng(
        &custom_state(&board),
        "p1",
        "play",
        json!({"card_id": "r1-01-4侍女"}),
    );
    let after = Board::decode(out.state.data.clone()).unwrap();
    assert_eq!(after.tokens["p1"], 1);
    assert_eq!(after.tokens["p2"], 1);
}

#[test]
fn king_swaps_hands_without_revealing_cards_and_projection_image_panels() {
    let mut board = base_board(3);
    board.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-7国王", Role::King),
            card("r1-02-3男爵", Role::Baron),
        ],
    );
    board
        .hands
        .insert("p2".into(), vec![card("r1-03-9公主", Role::Princess)]);
    board
        .hands
        .insert("p3".into(), vec![card("r1-04-1守卫", Role::Guard)]);
    let state = custom_state(&board);
    let before = view(&state, "p1", ViewerAccess::Player);
    let play = before.allowed_actions.iter().find(|a| a.action_type == "play").unwrap();
    let king = play.payload_schema["oneOf"].as_array().unwrap().iter().find(|b| b["properties"]["card_id"]["const"] == "r1-01-7国王").unwrap();
    let targets = king["properties"]["target_id"]["oneOf"].as_array().unwrap();
    assert!(targets.iter().any(|t| t["const"] == "p2"));
    assert!(!targets.iter().any(|t| t["const"] == "p1"));
    assert!(table_scene(&before).2[0].bindings.contains(&TableBinding::seats("target_id")));

    let out = apply_no_rng(
        &state,
        "p1",
        "play",
        json!({"card_id": "r1-01-7国王", "target_id": "p2"}),
    );
    assert_no_secret_leaks(&out.state, &out.events);

    let after = Board::decode(out.state.data.clone()).unwrap();
    assert_eq!(after.hands["p1"][0].id, "r1-03-9公主");
    assert_eq!(after.hands["p2"][0].id, "r1-02-3男爵");

    // 本人牌桌含自己换来的公主和刚打出的国王；他人看不到这两张手牌。
    let v1 = view(&out.state, "p1", ViewerAccess::Player);
    let assets_1 = table_assets(&v1);
    assert!(assets_1.contains(&"princess"));
    assert!(assets_1.contains(&"king"));
    assert!(!assets_1.contains(&"baron"));
    let hand = table_zone(&v1, "hand").expect("换牌后仍只给本人展示手牌");
    assert_eq!(hand.cards.len(), 1);
    assert_eq!(hand.cards[0].asset_id, "princess");
    assert_eq!(
        hand.cards[0].detail_placement,
        Some(TableCardDetailPlacement::Overlay)
    );
    assert!(table_scene(&v1).2.is_empty());

    let v3 = view(&out.state, "p3", ViewerAccess::Player);
    let assets_3 = table_assets(&v3);
    assert!(assets_3.contains(&"king"));
    assert!(assets_3.contains(&"guard"));
    assert!(!assets_3.contains(&"princess"));
    assert!(!assets_3.contains(&"baron"));
}

fn find_table_scene(node: &LayoutNode) -> Option<(&[TableSeat], &[TableZone], &[TableAction])> {
    match node {
        LayoutNode::Item {
            content: StageComponent::TableScene { seats, zones, actions },
            ..
        } => Some((seats, zones, actions)),
        LayoutNode::Row { children, .. } | LayoutNode::Column { children, .. } => {
            children.iter().find_map(find_table_scene)
        }
        LayoutNode::Item { .. } => None,
    }
}

fn table_scene(view: &ProjectedView) -> (&[TableSeat], &[TableZone], &[TableAction]) {
    view.ui_directives
        .iter()
        .find_map(|directive| match directive {
            UiDirective::Layout { root } => find_table_scene(root),
            _ => None,
        })
        .expect("视图应包含布局树中的牌桌")
}

fn assert_non_empty_layout(node: &LayoutNode) {
    match node {
        LayoutNode::Row { children, .. } | LayoutNode::Column { children, .. } => {
            assert!(!children.is_empty(), "布局容器不得为空");
            for child in children {
                assert_non_empty_layout(child);
            }
        }
        LayoutNode::Item { .. } => {}
    }
}

fn assert_schema_1_3_layout(view: &ProjectedView) {
    let layouts: Vec<_> = view
        .ui_directives
        .iter()
        .filter_map(|directive| match directive {
            UiDirective::Layout { root } => Some(root),
            _ => None,
        })
        .collect();
    assert_eq!(layouts.len(), 1, "每份投影应只包含一棵布局树");
    assert_non_empty_layout(layouts[0]);
    let raw = serde_json::to_string(&view.ui_directives).expect("序列化指令");
    assert!(!raw.contains("target_selector"), "不得再下发 target_selector");
    assert!(!raw.contains("center_note"), "不得再下发 center_note");
}

/// 取出牌桌中指定区域。
fn table_zone<'a>(view: &'a ProjectedView, id: &str) -> Option<&'a TableZone> {
    let (_, zones, _) = table_scene(view);
    zones.iter().find(|zone| zone.id == id)
}

/// 收集牌桌上出现的公开图片键。
fn table_assets(view: &ProjectedView) -> Vec<&str> {
    let (seats, zones, _) = table_scene(view);
    seats
        .iter()
        .flat_map(|seat| {
            seat.shown
                .iter()
                .map(|card| card.asset_id.as_str())
                .chain(seat.back_asset.as_deref())
                .chain(seat.token_asset.as_deref())
        })
        .chain(
            zones
                .iter()
                .flat_map(|zone| zone.cards.iter().map(|card| card.asset_id.as_str())),
        )
        .collect()
}

#[test]
fn multi_game_simulation_two_and_four_players_reach_victory_with_zero_leaks() {
    for (player_count, games) in [(2_u32, 6_u64), (4_u32, 6_u64)] {
        for seed in 1..=games {
            let (mut state, init_events, mut rng) =
                init(player_count, seed * 97 + u64::from(player_count));
            assert_no_secret_leaks(&state, &init_events);
            let mut steps = 0_u32;
            loop {
                if let Some(victory) = LoveLetter2019
                    .check_victory(CheckVictoryInput {
                        state: state.data.clone(),
                    })
                    .unwrap()
                {
                    assert_eq!(victory.reason, "affection");
                    assert!(!victory.winner_ids.is_empty());
                    assert_eq!(state.phase.name, "match_over");
                    break;
                }
                steps += 1;
                assert!(steps < 800, "模拟超过最大步数未分胜负");

                let active = state
                    .phase
                    .active_speaker_id
                    .clone()
                    .expect("未终局必有持麦席位");
                // 非持麦席位不获得超时兜底
                for seat_no in 1..=player_count {
                    let id = format!("p{seat_no}");
                    if id != active {
                        assert!(
                            LoveLetter2019
                                .get_fallback_action(FallbackActionInput {
                                    state: state.clone(),
                                    actor_id: id,
                                })
                                .unwrap()
                                .is_none()
                        );
                    }
                }
                let fb = LoveLetter2019
                    .get_fallback_action(FallbackActionInput {
                        state: state.clone(),
                        actor_id: active.clone(),
                    })
                    .unwrap()
                    .expect("当前持麦玩家必有合法兜底动作");
                assert_eq!(
                    validate(&state, &active, &fb.action_type, fb.payload.clone()),
                    ValidationResult::Valid
                );

                // play / keep 严禁消耗随机数，continue 开新一轮才允许使用 rng
                let out = if fb.action_type == "continue" {
                    LoveLetter2019
                        .apply_action(
                            ApplyActionInput {
                                state: state.clone(),
                                actor_id: active,
                                action: fb,
                            },
                            &mut rng,
                        )
                        .unwrap()
                } else {
                    apply_no_rng(&state, &active, &fb.action_type, fb.payload)
                };
                state = out.state;
                assert_no_secret_leaks(&state, &out.events);
            }
        }
    }
}

#[test]
fn static_guide_stays_out_of_seat_projections() {
    let (state, _, _) = init(4, 3);
    for player in ["p1", "p2"] {
        let projected = view(&state, player, ViewerAccess::Player);
        assert!(!table_assets(&projected).contains(&"reference"));
        assert!(
            !projected
                .ui_directives
                .iter()
                .any(|directive| matches!(directive, UiDirective::RulesGuide { .. }))
        );
    }
    let schema: Value =
        serde_json::from_str(include_str!("../ui_schema.json")).expect("读取静态规则");
    let guide = &schema["rules_guide"];
    assert_eq!(guide["title"], "怎么玩《情书》");
    let text = guide["sections"].to_string();
    for phrase in [
        "钟情标记",
        "暗置",
        "2 人 6 枚",
        "手牌点数相同",
        "侍女保护",
        "女伯爵",
    ] {
        assert!(text.contains(phrase), "规则说明缺少：{phrase}");
    }
}

#[test]
fn presentation_tracks_cards_and_isolates_priest_peek() {
    let mut board = base_board(3);
    board.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-2祭祀", Role::Priest),
            card("r1-02-4侍女", Role::Handmaid),
        ],
    );
    board
        .hands
        .insert("p2".into(), vec![card("r1-03-9公主", Role::Princess)]);
    board
        .hands
        .insert("p3".into(), vec![card("r1-04-1守卫", Role::Guard)]);
    board.deck = vec![card("r1-05-7国王", Role::King)];
    let state = custom_state(&board);

    let out = apply_no_rng(
        &state,
        "p1",
        "play",
        json!({"card_id": "r1-01-2祭祀", "target_id": "p2"}),
    );

    // 手牌投影带有稳定的 instance_id。
    let p1_view = view(&out.state, "p1", ViewerAccess::Player);
    let (_, p1_zones, _) = table_scene(&p1_view);
    let hand_ids: Vec<_> = p1_zones
        .iter()
        .find(|z| z.id == "hand")
        .map(|z| {
            z.cards
                .iter()
                .filter_map(|c| c.instance_id.as_deref())
                .collect::<Vec<_>>()
        })
        .unwrap();
    assert_eq!(hand_ids, vec!["r1-02-4侍女"]);

    let to_game_events = |viewer: &ViewerContext| -> Vec<GameEvent> {
        out.events
            .iter()
            .enumerate()
            .filter(|(_, e)| match &e.visibility {
                VisibilityScope::Public => true,
                VisibilityScope::Players { targets } => {
                    viewer.access == ViewerAccess::Player && targets.contains(&viewer.viewer_id)
                }
                _ => false,
            })
            .map(|(idx, e)| GameEvent {
                seq: idx as u64 + 1,
                event_type: e.event_type.clone(),
                actor_id: e.actor_id.clone(),
                payload: e.payload.clone(),
                visibility: e.visibility.clone(),
                created_at_ms: 0,
            })
            .collect()
    };

    let v_p1 = ViewerContext {
        viewer_id: "p1".into(),
        role_id: Some("player".into()),
        team_id: None,
        access: ViewerAccess::Player,
    };
    let v_p3 = ViewerContext {
        viewer_id: "p3".into(),
        role_id: Some("player".into()),
        team_id: None,
        access: ViewerAccess::Player,
    };
    let v_spec = ViewerContext {
        viewer_id: "spec".into(),
        role_id: None,
        team_id: None,
        access: ViewerAccess::Spectator,
    };

    let pres_p1 = LoveLetter2019
        .project_presentation(ProjectPresentationInput {
            state: out.state.clone(),
            viewer: v_p1.clone(),
            step_events: to_game_events(&v_p1),
        })
        .unwrap()
        .expect("出牌方应收到演出脚本");
    assert!(pres_p1.cues.iter().any(|c| {
        c.kind == MotionKind::Peek
            && c.face == Some(CardFace::Up)
            && matches!(&c.subject, Some(MotionSubject::Asset { asset_id, .. }) if asset_id == "princess")
    }));
    assert!(pres_p1.cues.iter().any(|c| {
        c.kind == MotionKind::Deliver && c.to == Some(BoardAnchor::slot("secret_drawer"))
    }));

    for (label, viewer) in [("p3", &v_p3), ("spec", &v_spec)] {
        let pres = LoveLetter2019
            .project_presentation(ProjectPresentationInput {
                state: out.state.clone(),
                viewer: viewer.clone(),
                step_events: to_game_events(viewer),
            })
            .unwrap()
            .expect("旁观者应收到公开演出脚本");
        let serialized = serde_json::to_string(&pres).unwrap();
        assert!(
            !serialized.contains("princess") && !serialized.contains("r1-03"),
            "{label} 演出脚本不得泄露被查验手牌：{serialized}"
        );
        assert!(
            pres.cues
                .iter()
                .any(|c| { c.kind == MotionKind::Peek && c.face == Some(CardFace::Down) })
        );
    }
}

#[test]
fn presentation_covers_guard_king_baron_tie_and_showdown() {
    let to_game_events = |events: &[NewEvent], viewer: &ViewerContext| -> Vec<GameEvent> {
        events
            .iter()
            .enumerate()
            .filter(|(_, e)| match &e.visibility {
                VisibilityScope::Public => true,
                VisibilityScope::Players { targets } => {
                    viewer.access == ViewerAccess::Player && targets.contains(&viewer.viewer_id)
                }
                _ => false,
            })
            .map(|(idx, e)| GameEvent {
                seq: idx as u64 + 1,
                event_type: e.event_type.clone(),
                actor_id: e.actor_id.clone(),
                payload: e.payload.clone(),
                visibility: e.visibility.clone(),
                created_at_ms: 0,
            })
            .collect()
    };

    // 1. 守卫猜中：产生声明浮字、亮牌弃置与出局原语。
    let mut guard_board = base_board(3);
    guard_board.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-1守卫", Role::Guard),
            card("r1-02-4侍女", Role::Handmaid),
        ],
    );
    guard_board
        .hands
        .insert("p2".into(), vec![card("r1-03-5王子", Role::Prince)]);
    guard_board
        .hands
        .insert("p3".into(), vec![card("r1-04-2祭祀", Role::Priest)]);
    let guard_out = apply_no_rng(
        &custom_state(&guard_board),
        "p1",
        "play",
        json!({"card_id": "r1-01-1守卫", "target_id": "p2", "guess": 5}),
    );
    let v_p1 = viewer("p1", ViewerAccess::Player);
    let v_p3 = viewer("p3", ViewerAccess::Player);
    let guard_pres = LoveLetter2019
        .project_presentation(ProjectPresentationInput {
            state: guard_out.state.clone(),
            viewer: v_p1.clone(),
            step_events: to_game_events(&guard_out.events, &v_p1),
        })
        .unwrap()
        .unwrap();
    assert!(guard_pres.cues.iter().any(|c| {
        c.kind == MotionKind::Float && c.result.as_deref() == Some("声明 5·王子")
    }));
    assert!(guard_pres.cues.iter().any(|c| {
        c.kind == MotionKind::Eliminate && c.result.as_deref() == Some("守卫命中")
    }));

    // 2. 国王换牌：双方各自收到明面 Deliver，旁观席位仅见牌背 Swap，不泄露牌编号。
    let mut king_board = base_board(3);
    king_board.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-7国王", Role::King),
            card("r1-02-4侍女", Role::Handmaid),
        ],
    );
    king_board
        .hands
        .insert("p2".into(), vec![card("r1-03-9公主", Role::Princess)]);
    king_board
        .hands
        .insert("p3".into(), vec![card("r1-04-1守卫", Role::Guard)]);
    let king_out = apply_no_rng(
        &custom_state(&king_board),
        "p1",
        "play",
        json!({"card_id": "r1-01-7国王", "target_id": "p2"}),
    );
    let king_p1 = LoveLetter2019
        .project_presentation(ProjectPresentationInput {
            state: king_out.state.clone(),
            viewer: v_p1.clone(),
            step_events: to_game_events(&king_out.events, &v_p1),
        })
        .unwrap()
        .unwrap();
    assert!(king_p1.cues.iter().any(|c| c.kind == MotionKind::Swap));
    assert!(king_p1.cues.iter().any(|c| {
        c.kind == MotionKind::Deliver
            && c.to == Some(BoardAnchor::instance("r1-03-9公主"))
            && c.face == Some(CardFace::Up)
    }));

    let king_p3 = LoveLetter2019
        .project_presentation(ProjectPresentationInput {
            state: king_out.state.clone(),
            viewer: v_p3.clone(),
            step_events: to_game_events(&king_out.events, &v_p3),
        })
        .unwrap()
        .unwrap();
    let king_p3_json = serde_json::to_string(&king_p3).unwrap();
    assert!(!king_p3_json.contains("r1-03-9公主") && !king_p3_json.contains("princess"));

    // 3. 牌库耗尽结算：全员摊牌 Flip、计分 Count 与轮次结算 Phase。
    let mut end_board = base_board(2);
    end_board.deck.clear();
    end_board.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-0间谍", Role::Spy),
            card("r1-02-8女伯爵", Role::Countess),
        ],
    );
    end_board
        .hands
        .insert("p2".into(), vec![card("r1-03-5王子", Role::Prince)]);
    let end_out = apply_no_rng(
        &custom_state(&end_board),
        "p1",
        "play",
        json!({"card_id": "r1-01-0间谍"}),
    );
    let end_pres = LoveLetter2019
        .project_presentation(ProjectPresentationInput {
            state: end_out.state.clone(),
            viewer: v_p1.clone(),
            step_events: to_game_events(&end_out.events, &v_p1),
        })
        .unwrap()
        .unwrap();
    assert!(end_pres.cues.iter().any(|c| c.kind == MotionKind::Flip));
    assert!(end_pres.cues.iter().any(|c| c.kind == MotionKind::Count));
    assert!(end_pres.cues.iter().any(|c| c.kind == MotionKind::Phase));
    assert!(
        end_pres
            .cues
            .iter()
            .any(|c| { c.kind == MotionKind::Badge && c.result.as_deref() == Some("+1 间谍") })
    );
}

#[test]
fn state_projection_omits_visual_keys_duplicates_and_empty_shells() {
    let (state, _, _) = init(3, 19);
    let board = Board::decode(state.data.clone()).unwrap();
    let v = view(&state, &board.active_player, ViewerAccess::Player);

    // 开局常规出牌阶段：省略空壳字段、无派生副本、摘要不复述分数字段。
    assert!(v.public_state.get("discards_by_player").is_none());
    assert!(v.public_state.get("protected_ids").is_none());
    assert!(v.public_state.get("discards").is_none());
    assert!(v.public_state.get("last_played").is_none());
    assert!(v.public_state.get("round_result").is_none());
    assert!(v.public_state.get("victory").is_none());
    assert!(
        !v.public_state["summary"]
            .as_str()
            .unwrap()
            .contains("钟情标记（目标")
    );
    assert!(v.private_state.get("priest_peeks").is_none());
    assert!(v.private_state.get("chancellor_pending").is_none());

    // 打出一张牌后：弃牌与 last_played 不含视觉键 asset_id / role_id / caption。
    let mut custom = base_board(2);
    custom.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-4侍女", Role::Handmaid),
            card("r1-02-3男爵", Role::Baron),
        ],
    );
    custom
        .hands
        .insert("p2".into(), vec![card("r1-03-1守卫", Role::Guard)]);
    let played = apply_no_rng(
        &custom_state(&custom),
        "p1",
        "play",
        json!({"card_id": "r1-01-4侍女"}),
    );
    let after = view(&played.state, "p2", ViewerAccess::Player);
    assert_eq!(after.public_state["protected_ids"], json!(["p1"]));
    let discard = &after.public_state["discards"][0];
    assert_eq!(discard["rank"], 4);
    assert_eq!(discard["name"], "侍女");
    assert!(discard.get("asset_id").is_none());
    assert!(discard.get("role_id").is_none());
    let last = &after.public_state["last_played"];
    assert_eq!(last["actor_id"], "p1");
    assert_eq!(last["rank"], 4);
    assert!(last.get("asset_id").is_none());
    assert!(last.get("role_id").is_none());
    assert!(last.get("caption").is_none());
}

#[test]
fn one_of_schemas_avoid_top_level_duplication_while_keeping_titles() {
    let mut board = base_board(2);
    board.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-4侍女", Role::Handmaid),
            card("r1-02-1守卫", Role::Guard),
        ],
    );
    board
        .hands
        .insert("p2".into(), vec![card("r1-03-2祭祀", Role::Priest)]);
    let play_view = view(&custom_state(&board), "p1", ViewerAccess::Player);
    let play_schema = &play_view.allowed_actions[0].payload_schema;
    assert!(play_schema.get("required").is_none());
    assert!(play_schema["properties"]["card_id"].get("enum").is_none());
    assert!(play_schema["properties"]["target_id"].get("enum").is_none());
    assert!(play_schema["properties"]["guess"].get("enum").is_none());
    assert_eq!(
        play_schema["properties"]["card_id"]["title"],
        "要打出的手牌"
    );
    assert_eq!(play_schema["properties"]["guess"]["title"], "声明角色");
    let branches = play_schema["oneOf"].as_array().unwrap();
    assert_eq!(branches.len(), 2);
    assert!(branches.iter().all(|b| b["additionalProperties"] == false));
    assert!(branches.iter().all(|b| b.get("type").is_none()));

    board.stage = Stage::Chancellor;
    board.hands.insert(
        "p1".into(),
        vec![
            card("r1-04-7国王", Role::King),
            card("r1-05-1守卫", Role::Guard),
            card("r1-06-2祭祀", Role::Priest),
        ],
    );
    let keep_view = view(&custom_state(&board), "p1", ViewerAccess::Player);
    let keep_schema = &keep_view.allowed_actions[0].payload_schema;
    assert!(keep_schema.get("required").is_none());
    assert!(keep_schema.get("additionalProperties").is_none());
    assert!(keep_schema["properties"]["card_id"].get("enum").is_none());
    assert!(keep_schema["properties"]["bottom"].get("enum").is_none());
    assert!(keep_schema["properties"]["bottom"].get("items").is_none());
    assert!(
        keep_schema["properties"]["bottom"]["title"]
            .as_str()
            .unwrap()
            .contains("前者先被抽到")
    );
    let keep_branches = keep_schema["oneOf"].as_array().unwrap();
    assert_eq!(keep_branches.len(), 3);
    assert!(
        keep_branches
            .iter()
            .all(|b| b["additionalProperties"] == false && b.get("type").is_none())
    );
}

#[test]
fn schema_1_3_layout_and_target_schemas_cover_all_phases_and_viewers() {
    let mut board = base_board(3);
    board.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-1守卫", Role::Guard),
            card("r1-02-5王子", Role::Prince),
        ],
    );
    board
        .hands
        .insert("p2".into(), vec![card("r1-03-4侍女", Role::Handmaid)]);
    board
        .hands
        .insert("p3".into(), vec![card("r1-04-7国王", Role::King)]);
    let state = custom_state(&board);

    // 1. 出牌阶段：根为单棵 Layout，无 target_selector / center_note，target_id 与 guess 使用带标题 oneOf。
    let active_view = view(&state, "p1", ViewerAccess::Player);
    assert_schema_1_3_layout(&active_view);
    let branches = active_view.allowed_actions[0].payload_schema["oneOf"]
        .as_array()
        .unwrap();
    let guard = branches
        .iter()
        .find(|b| b["properties"]["card_id"]["const"] == "r1-01-1守卫")
        .unwrap();
    assert_eq!(
        guard["properties"]["target_id"]["oneOf"],
        json!([
            {"const": "p2", "title": "2号"},
            {"const": "p3", "title": "3号"}
        ])
    );
    assert_eq!(
        guard["properties"]["guess"]["oneOf"][0],
        json!({"const": 0, "title": "0·间谍"})
    );
    let prince = branches
        .iter()
        .find(|b| b["properties"]["card_id"]["const"] == "r1-02-5王子")
        .unwrap();
    assert_eq!(
        prince["properties"]["target_id"]["oneOf"],
        json!([
            {"const": "p2", "title": "2号"},
            {"const": "p3", "title": "3号"},
            {"const": "p1", "title": "1号"}
        ])
    );

    // 2. 非行动玩家、普通观众、授权复盘均满足 Schema 1.3 布局树与隐私边界。
    for (id, access, has_drawer) in [
        ("p2", ViewerAccess::Player, true),
        ("guest", ViewerAccess::Spectator, false),
        ("replay", ViewerAccess::AuthorizedReplay, true),
    ] {
        let v = view(&state, id, access);
        assert_schema_1_3_layout(&v);
        assert!(v.allowed_actions.is_empty());
        assert_eq!(
            v.ui_directives
                .iter()
                .any(|d| matches!(d, UiDirective::SecretDrawer { .. })),
            has_drawer
        );
    }

    // 大臣的置底牌按点击顺序提交。
    let mut chan = board.clone();
    chan.stage = Stage::Chancellor;
    chan.hands.insert(
        "p1".into(),
        vec![
            card("r1-10-7国王", Role::King),
            card("r1-11-1守卫", Role::Guard),
            card("r1-12-2祭祀", Role::Priest),
        ],
    );
    let chan_view = view(&custom_state(&chan), "p1", ViewerAccess::Player);
    assert_schema_1_3_layout(&chan_view);
    let keep = &table_scene(&chan_view).2[0];
    assert_eq!(keep.action_type, "keep");
    assert!(keep.bindings.iter().any(|b| b.ordered == Some(true) && b.assign.contains_key("bottom")));

    // 4. 终局阶段所有视角均为合法布局树。
    let mut end = base_board(2);
    end.deck.clear();
    end.tokens.insert("p1".into(), end.target_tokens - 1);
    end.hands.insert(
        "p1".into(),
        vec![
            card("r1-01-4侍女", Role::Handmaid),
            card("r1-02-9公主", Role::Princess),
        ],
    );
    end.hands
        .insert("p2".into(), vec![card("r1-03-1守卫", Role::Guard)]);
    let over = apply_no_rng(
        &custom_state(&end),
        "p1",
        "play",
        json!({"card_id": "r1-01-4侍女"}),
    );
    assert_eq!(over.state.phase.name, "match_over");
    for v in [
        view(&over.state, "p1", ViewerAccess::Player),
        view(&over.state, "guest", ViewerAccess::Spectator),
    ] {
        assert_schema_1_3_layout(&v);
        assert!(v.allowed_actions.is_empty());
        assert!(v.public_state["summary"].as_str().is_some_and(|s| !s.is_empty()));
    }
}
