//! 链式桌面演出脚本构建器
//!
//! 职责：
//!   1. 为 WASM 插件提供零标准库依赖的流式 API，按拍序构造 `Presentation` 与 `MotionCue`。
//!   2. 统一空指令归一化，避免插件下发无效的空演出批次。

use alloc::{string::String, vec::Vec};

use crate::abi::{
    BoardAnchor, CardFace, MotionCue, MotionKind, MotionSubject, Presentation, PresentationMode,
};

impl BoardAnchor {
    /// 构造牌桌区域锚点。
    pub fn zone(id: impl Into<String>) -> Self {
        Self::Zone { id: id.into() }
    }

    /// 构造玩家席位锚点。
    pub fn seat(actor_id: impl Into<String>) -> Self {
        Self::Seat {
            actor_id: actor_id.into(),
        }
    }

    /// 构造牌堆锚点。
    pub fn pile(id: impl Into<String>) -> Self {
        Self::Pile { id: id.into() }
    }

    /// 构造终局实体实例锚点。
    pub fn instance(id: impl Into<String>) -> Self {
        Self::Instance { id: id.into() }
    }

    /// 构造数值条、抽屉或属性槽位锚点。
    pub fn slot(id: impl Into<String>) -> Self {
        Self::Slot { id: id.into() }
    }

    /// 构造沙盒面板或异构棋盘的自定义逻辑锚点。
    pub fn custom(id: impl Into<String>) -> Self {
        Self::Custom { id: id.into() }
    }
}

impl MotionSubject {
    /// 构造可追踪实体的演出主体。
    pub fn instance(
        id: impl Into<String>,
        asset_id: Option<String>,
        label: Option<String>,
    ) -> Self {
        Self::Instance {
            id: id.into(),
            asset_id,
            label,
        }
    }

    /// 构造匿名公开资源贴图主体。
    pub fn asset(asset_id: impl Into<String>, label: Option<String>) -> Self {
        Self::Asset {
            asset_id: asset_id.into(),
            label,
        }
    }

    /// 构造从堆叠拆出的匿名件主体。
    pub fn stack_item(asset_id: Option<String>, label: Option<String>, count: Option<u32>) -> Self {
        Self::StackItem {
            asset_id,
            label,
            count,
        }
    }
}

/// 单条正交演出原语的链式构建器。
#[derive(Debug, Clone)]
pub struct CueBuilder {
    cue: MotionCue,
}

impl CueBuilder {
    /// 以指定演出原语动词创建构建器。
    pub fn new(kind: MotionKind) -> Self {
        Self {
            cue: MotionCue {
                group: 0,
                kind,
                subject: None,
                from: None,
                to: None,
                via: Vec::new(),
                face: None,
                count_from: None,
                count_to: None,
                index: None,
                angle: None,
                result: None,
                card_asset: None,
                title: None,
                detail: None,
                hold_ms: None,
            },
        }
    }

    /// 显式覆写该指令所属拍序编号。
    pub fn group(mut self, group: u16) -> Self {
        self.cue.group = group;
        self
    }

    /// 设置演出主体。
    pub fn subject(mut self, subject: MotionSubject) -> Self {
        self.cue.subject = Some(subject);
        self
    }

    /// 设置起点锚点。
    pub fn from(mut self, anchor: BoardAnchor) -> Self {
        self.cue.from = Some(anchor);
        self
    }

    /// 设置目标锚点。
    pub fn to(mut self, anchor: BoardAnchor) -> Self {
        self.cue.to = Some(anchor);
        self
    }

    /// 追加一个查看者可见的途经锚点。
    pub fn via(mut self, anchor: BoardAnchor) -> Self {
        self.cue.via.push(anchor);
        self
    }

    /// 设置目标牌面朝向（须已按查看者视角裁剪）。
    pub fn face(mut self, face: CardFace) -> Self {
        self.cue.face = Some(face);
        self
    }

    /// 设置数值滚动起止值。
    pub fn count(mut self, from: i64, to: i64) -> Self {
        self.cue.count_from = Some(from);
        self.cue.count_to = Some(to);
        self
    }

    /// 设置插入下标等位置序号参数。
    pub fn index(mut self, index: u32) -> Self {
        self.cue.index = Some(index);
        self
    }

    /// 设置横置或旋转角度（度）。
    pub fn angle(mut self, angle: i32) -> Self {
        self.cue.angle = Some(angle);
        self
    }

    /// 设置骰面、硬币面或短句浮字结果。
    pub fn result(mut self, result: impl Into<String>) -> Self {
        self.cue.result = Some(result.into());
        self
    }

    /// 设置队列或转场模式下展示的卡图素材键。
    pub fn card_asset(mut self, asset_id: impl Into<String>) -> Self {
        self.cue.card_asset = Some(asset_id.into());
        self
    }

    /// 设置标题文案。
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.cue.title = Some(title.into());
        self
    }

    /// 设置说明正文。
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.cue.detail = Some(detail.into());
        self
    }

    /// 设置窥视或队列停留基线（毫秒）。
    pub fn hold_ms(mut self, ms: u32) -> Self {
        self.cue.hold_ms = Some(ms);
        self
    }

    /// 输出完整的演出原语指令。
    pub fn build(self) -> MotionCue {
        self.cue
    }
}

/// 按拍序编排单批次 `Presentation` 的链式构建器。
#[derive(Debug, Clone)]
pub struct PresentationBuilder {
    batch_id: String,
    mode: PresentationMode,
    group: u16,
    cues: Vec<MotionCue>,
}

impl PresentationBuilder {
    /// 创建常规快播（`Immediate`）模式的构建器。
    pub fn new(batch_id: impl Into<String>) -> Self {
        Self {
            batch_id: batch_id.into(),
            mode: PresentationMode::Immediate,
            group: 0,
            cues: Vec::new(),
        }
    }

    /// 创建可跳过分拍队列（`Queue`）模式的构建器。
    pub fn queue(batch_id: impl Into<String>) -> Self {
        Self {
            batch_id: batch_id.into(),
            mode: PresentationMode::Queue,
            group: 0,
            cues: Vec::new(),
        }
    }

    /// 切换调度模式。
    pub fn mode(mut self, mode: PresentationMode) -> Self {
        self.mode = mode;
        self
    }

    /// 推进到下一拍，使后续追加的指令在当前拍结束后播放。
    pub fn next_group(&mut self) -> &mut Self {
        if !self.cues.is_empty() {
            self.group = self.group.saturating_add(1);
        }
        self
    }

    /// 返回当前拍序编号。
    pub fn current_group(&self) -> u16 {
        self.group
    }

    /// 将已构造的 `CueBuilder` 放入当前拍并行队列。
    pub fn push(&mut self, cue: CueBuilder) -> &mut Self {
        let mut built = cue.build();
        built.group = self.group;
        self.cues.push(built);
        self
    }

    /// 直接追加一条 `MotionCue`，保留其自带的 `group`。
    pub fn push_raw(&mut self, cue: MotionCue) -> &mut Self {
        self.cues.push(cue);
        self
    }

    /// 完成构建；若未添加任何指令则返回 `None`。
    pub fn build(self) -> Option<Presentation> {
        (!self.cues.is_empty()).then_some(Presentation {
            batch_id: self.batch_id,
            mode: self.mode,
            cues: self.cues,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_groups_cues_and_normalizes_empty_batches() {
        assert!(PresentationBuilder::new("1").build().is_none());

        let mut builder = PresentationBuilder::queue("42");
        builder
            .push(
                CueBuilder::new(MotionKind::Roll)
                    .to(BoardAnchor::custom("mail_slot"))
                    .result("6")
                    .title("掷骰投递")
                    .detail("投递点数为 6"),
            )
            .push(CueBuilder::new(MotionKind::Highlight).to(BoardAnchor::seat("alice")))
            .next_group()
            .push(
                CueBuilder::new(MotionKind::Deliver)
                    .from(BoardAnchor::seat("alice"))
                    .to(BoardAnchor::custom("mail_slot"))
                    .via(BoardAnchor::zone("center"))
                    .hold_ms(500),
            );

        let pres = builder.build().expect("非空批次应返回 Presentation");
        assert_eq!(pres.batch_id, "42");
        assert_eq!(pres.mode, PresentationMode::Queue);
        assert_eq!(pres.cues.len(), 3);
        assert_eq!(pres.cues[0].group, 0);
        assert_eq!(pres.cues[1].group, 0);
        assert_eq!(pres.cues[2].group, 1);
        assert_eq!(pres.cues[2].via, alloc::vec![BoardAnchor::zone("center")]);
    }
}
