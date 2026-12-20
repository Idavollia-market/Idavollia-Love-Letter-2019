//! 2019 版《情书》角色与 21 张牌库定义
//!
//! 职责：
//!   1. 定义 0–9 十种角色的点数、牌面印刷名、公开图片标识与规则简述。
//!   2. 生成每轮确定性顺序的 21 张牌实例。

use alloc::{format, string::String, vec::Vec};
use serde::{Deserialize, Serialize};

/// 2019 版《情书》的十种宫廷角色，枚举值即卡牌点数。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Role {
    Spy,
    Guard,
    Priest,
    Baron,
    Handmaid,
    Prince,
    Chancellor,
    King,
    Countess,
    Princess,
}

impl Role {
    /// 按点数升序排列的全部角色。
    pub(super) const ALL: [Self; 10] = [
        Self::Spy,
        Self::Guard,
        Self::Priest,
        Self::Baron,
        Self::Handmaid,
        Self::Prince,
        Self::Chancellor,
        Self::King,
        Self::Countess,
        Self::Princess,
    ];

    /// 守卫允许声明的全部非守卫角色点数。
    pub(super) const NON_GUARD_RANKS: [u8; 9] = [0, 2, 3, 4, 5, 6, 7, 8, 9];

    /// 返回卡牌点数（0 到 9）。
    pub(super) const fn rank(self) -> u8 {
        match self {
            Self::Spy => 0,
            Self::Guard => 1,
            Self::Priest => 2,
            Self::Baron => 3,
            Self::Handmaid => 4,
            Self::Prince => 5,
            Self::Chancellor => 6,
            Self::King => 7,
            Self::Countess => 8,
            Self::Princess => 9,
        }
    }

    /// 按点数还原角色。
    pub(super) const fn from_rank(rank: u8) -> Option<Self> {
        match rank {
            0 => Some(Self::Spy),
            1 => Some(Self::Guard),
            2 => Some(Self::Priest),
            3 => Some(Self::Baron),
            4 => Some(Self::Handmaid),
            5 => Some(Self::Prince),
            6 => Some(Self::Chancellor),
            7 => Some(Self::King),
            8 => Some(Self::Countess),
            9 => Some(Self::Princess),
            _ => None,
        }
    }

    /// 返回与 `ui_schema.json` 中 `assets.images` 一致的公开图片键。
    pub(super) const fn asset_id(self) -> &'static str {
        match self {
            Self::Spy => "spy",
            Self::Guard => "guard",
            Self::Priest => "priest",
            Self::Baron => "baron",
            Self::Handmaid => "handmaid",
            Self::Prince => "prince",
            Self::Chancellor => "chancellor",
            Self::King => "king",
            Self::Countess => "countess",
            Self::Princess => "princess",
        }
    }

    /// 返回牌面印刷的中文角色名（2 点牌按牌面印刷为「祭祀」）。
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Spy => "间谍",
            Self::Guard => "守卫",
            Self::Priest => "祭祀",
            Self::Baron => "男爵",
            Self::Handmaid => "侍女",
            Self::Prince => "王子",
            Self::Chancellor => "大臣",
            Self::King => "国王",
            Self::Countess => "女伯爵",
            Self::Princess => "公主",
        }
    }

    /// 返回该角色在 21 张牌库中的固定张数。
    pub(super) const fn copies(self) -> usize {
        match self {
            Self::Spy => 2,
            Self::Guard => 6,
            Self::Priest => 2,
            Self::Baron => 2,
            Self::Handmaid => 2,
            Self::Prince => 2,
            Self::Chancellor => 2,
            Self::King => 1,
            Self::Countess => 1,
            Self::Princess => 1,
        }
    }

    /// 返回叠印在牌面羊皮纸框内的精炼大字规则文案。
    pub(super) const fn card_text(self) -> &'static str {
        match self {
            Self::Spy => "轮末若你未出局，且仅你打出或弃置过间谍，得1枚标记。",
            Self::Guard => "指定另一人并猜1种非守卫角色；猜中则对方出局。",
            Self::Priest => "选择另一名玩家，秘密查看他的手牌。",
            Self::Baron => "与另一人秘密比点数，点数小者出局；平点无事。",
            Self::Handmaid => "直到你下回合开始前，其他玩家不能以你为目标。",
            Self::Prince => "令任意一人（含自己）弃掉手牌重抽1张；弃公主出局。",
            Self::Chancellor => "抽2张牌，从3张手牌留1张，余2张按顺序置牌库底。",
            Self::King => "选择另一名玩家，与他秘密交换手牌。",
            Self::Countess => "若你手中同时有国王或王子，本回合必须打出本牌。",
            Self::Princess => "当你打出或弃掉公主时，你本轮立即出局。",
        }
    }
}

/// 牌库与手牌中带唯一实例编号的一张牌。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Card {
    /// 仅属于当前轮次的牌实例编号，绝不写入公开状态或公共事件。
    pub(super) id: String,
    pub(super) role: Role,
}

/// 按固定顺序构造指定轮次的 21 张牌库，洗牌前不含任何随机性。
pub(super) fn build_deck(round: u32) -> Vec<Card> {
    let mut deck = Vec::with_capacity(21);
    let mut seq = 0_u8;
    for role in Role::ALL {
        for _ in 0..role.copies() {
            seq += 1;
            deck.push(Card {
                id: format!("r{round}-{seq:02}-{}{}", role.rank(), role.name()),
                role,
            });
        }
    }
    deck
}
