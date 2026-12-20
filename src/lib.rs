//! 2019 版《情书》WASM 规则入口
//!
//! 职责：
//!   1. 接入无 WASI 的 WASM 插件 ABI，管理 2 至 6 人《情书》整场对局。
//!   2. 保证每席视图与事件流严格隔离私密手牌、暗置牌与剩余牌库。

#![cfg_attr(not(test), no_std)]

extern crate alloc;
// 使用目标工具链的分配器与 panic 运行时，规则逻辑仅依赖 core 与 alloc。
#[cfg(not(test))]
extern crate std;

mod actions;
mod cards;
mod presentation;
mod state;
mod view;

use alloc::{
    collections::{BTreeMap, BTreeSet},
    vec::Vec,
};
use plugin_sdk::{AtpPlugin, PluginRng, abi::*, export_plugin};

use state::Board;

/// 2019 版《情书》无状态规则裁决器。
#[derive(Default)]
pub struct LoveLetter2019;

impl AtpPlugin for LoveLetter2019 {
    fn init_game(
        &self,
        mut input: InitGameInput,
        rng: &mut impl PluginRng,
    ) -> Result<InitGameOutput, AbiError> {
        if input.players.iter().any(|player| player.seat_no == 0) {
            return Err(AbiError::new("invalid_players", "座号必须从 1 开始"));
        }
        if input
            .players
            .iter()
            .any(|player| player.player_type == PlayerType::Npc)
        {
            return Err(AbiError::new("invalid_players", "情书不支持 NPC 席位"));
        }
        input
            .players
            .retain(|player| player.player_type != PlayerType::Gm);
        input.players.sort_unstable_by_key(|player| player.seat_no);

        let ids: BTreeSet<_> = input.players.iter().map(|player| &player.id).collect();
        if !(2..=6).contains(&input.players.len())
            || ids.len() != input.players.len()
            || input
                .players
                .iter()
                .any(|player| player.id.trim().is_empty() || player.display_name.trim().is_empty())
            || input
                .players
                .windows(2)
                .any(|pair| pair[0].seat_no == pair[1].seat_no)
        {
            return Err(AbiError::new(
                "invalid_players",
                "需要 2 到 6 个标识、昵称与座次均有效且各不相同的参战席位",
            ));
        }

        let seats: Vec<PlayerSeatView> = input
            .players
            .into_iter()
            .map(|player| PlayerSeatView {
                actor_id: player.id,
                seat_no: player.seat_no,
                display_name: player.display_name,
            })
            .collect();
        let identities: BTreeMap<_, _> = seats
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
        let mut events = Vec::new();
        let board = Board::open(input.room_id, seats, rng, &mut events)?;
        Ok(InitGameOutput {
            state: PluginState {
                phase: board.phase(),
                data: board.encode()?,
                identities,
            },
            events,
        })
    }

    fn project_view(&self, input: ProjectViewInput) -> Result<ProjectedView, AbiError> {
        Ok(Board::decode(input.state.data)?.project(input.viewer))
    }

    fn project_presentation(
        &self,
        input: ProjectPresentationInput,
    ) -> Result<Option<Presentation>, AbiError> {
        Ok(Board::decode(input.state.data)?.presentation(&input.viewer, &input.step_events))
    }

    fn validate_action(&self, input: ValidateActionInput) -> Result<ValidationResult, AbiError> {
        let board = Board::decode(input.state)?;
        Ok(match board.parse_action(&input.actor_id, &input.action) {
            Ok(_) => ValidationResult::Valid,
            Err(rejection) => rejection.validation(),
        })
    }

    fn apply_action(
        &self,
        input: ApplyActionInput,
        rng: &mut impl PluginRng,
    ) -> Result<ApplyActionOutput, AbiError> {
        let mut state = input.state;
        let mut board = Board::decode(state.data)?;
        let action = board
            .parse_action(&input.actor_id, &input.action)
            .map_err(|rejection| rejection.abi())?;
        let mut events = Vec::new();
        board.apply(&input.actor_id, action, rng, &mut events)?;
        let phase = board.phase();
        // 连续出牌回合共享阶段名与轮次，每次轮换持麦席位都需要重入阶段以刷新计时与视图版本。
        let reenter_phase = phase.name == state.phase.name
            && phase.round_num == state.phase.round_num
            && phase.active_speaker_id != state.phase.active_speaker_id;
        state.phase = phase;
        state.data = board.encode()?;
        Ok(ApplyActionOutput {
            state,
            events,
            reenter_phase,
        })
    }

    fn check_victory(&self, input: CheckVictoryInput) -> Result<Option<VictoryResult>, AbiError> {
        Ok(Board::decode(input.state)?.victory())
    }

    fn get_fallback_action(
        &self,
        input: FallbackActionInput,
    ) -> Result<Option<GameAction>, AbiError> {
        Ok(Board::decode(input.state.data)?.fallback(&input.actor_id))
    }
}

export_plugin!(LoveLetter2019);

/// 验证全部卡牌规则、防泄密隔离、确定性洗牌与多局模拟。
#[cfg(test)]
mod tests;
