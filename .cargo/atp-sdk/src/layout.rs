//! 舞台布局树。行列共享容器选项，所有节点共享尺寸和身份字段。

use crate::wire::{StageComponent, UiDirective};
use alloc::{string::String, vec::Vec};
use serde::{Deserialize, Serialize};

/// 轴向尺寸。权重只可用于父容器主轴。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutSize {
    Auto,
    Fill,
    Px(u32),
    Fr(u32),
    /// 仅用于高度，按舞台可用视口高度的百分比计算。
    Vh(u32),
}

/// 间距预设，分别对应 0、8、12、16 CSS 像素。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GapToken {
    None,
    Sm,
    Md,
    Lg,
}

/// 容器间距也可直接使用整数像素。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Spacing {
    Token(GapToken),
    Px(u32),
}

/// 交叉轴对齐方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    Start,
    Center,
    End,
}

/// 主轴正余白的分配方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Justify {
    Start,
    Center,
    End,
    SpaceBetween,
}

/// 行放不下时的顺序重排策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Collapse {
    Stack,
    Wrap,
}

/// 共享尺寸属性。省略字段由客户端按局部空间求值。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutProps {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<LayoutSize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<LayoutSize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aspect_ratio: Option<[u32; 2]>,
}

/// 行列对子项的排列约定。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerProps {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<Spacing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<Spacing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<Align>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub justify: Option<Justify>,
}

/// 行、列或一个可见组件。线上的属性直接位于节点上。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum LayoutNode {
    Row {
        #[serde(flatten)]
        props: LayoutProps,
        #[serde(flatten)]
        container: ContainerProps,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        collapse: Option<Collapse>,
        children: Vec<LayoutNode>,
    },
    Column {
        #[serde(flatten)]
        props: LayoutProps,
        #[serde(flatten)]
        container: ContainerProps,

        children: Vec<LayoutNode>,
    },
    Item {
        #[serde(flatten)]
        props: LayoutProps,
        content: StageComponent,
    },
}

/// 创建唯一的舞台指令。
pub fn layout(root: LayoutNode) -> UiDirective {
    UiDirective::Layout { root }
}

/// 创建横向容器。
pub fn row(children: impl IntoIterator<Item = LayoutNode>) -> LayoutNode {
    LayoutNode::Row {
        props: Default::default(),
        container: Default::default(),
        collapse: None,
        children: children.into_iter().collect(),
    }
}
/// 创建纵向容器。
pub fn column(children: impl IntoIterator<Item = LayoutNode>) -> LayoutNode {
    LayoutNode::Column {
        props: Default::default(),
        container: Default::default(),
        children: children.into_iter().collect(),
    }
}
/// 将一个显示组件放入舞台。
pub fn item(content: StageComponent) -> LayoutNode {
    LayoutNode::Item {
        props: Default::default(),
        content,
    }
}
/// 按内容确定尺寸。
pub fn auto() -> LayoutSize {
    LayoutSize::Auto
}
/// 填充可分配空间。
pub fn fill() -> LayoutSize {
    LayoutSize::Fill
}
/// 指定主轴权重。
pub fn fr(n: u32) -> LayoutSize {
    LayoutSize::Fr(n)
}
/// 指定偏好的像素尺寸。
pub fn px(n: u32) -> LayoutSize {
    LayoutSize::Px(n)
}
/// 按舞台可用高度的正整数百分比分配外框，嵌套时仍以舞台为准。
pub fn vh(n: u32) -> LayoutSize {
    assert!(n > 0, "vh 必须为正整数");
    LayoutSize::Vh(n)
}
impl From<u32> for Spacing {
    fn from(v: u32) -> Self {
        Self::Px(v)
    }
}
impl From<GapToken> for Spacing {
    fn from(v: GapToken) -> Self {
        Self::Token(v)
    }
}

impl LayoutNode {
    fn props(&mut self) -> &mut LayoutProps {
        match self {
            Self::Row { props, .. } | Self::Column { props, .. } | Self::Item { props, .. } => {
                props
            }
        }
    }
    fn container(&mut self) -> &mut ContainerProps {
        match self {
            Self::Row { container, .. } | Self::Column { container, .. } => container,
            Self::Item { .. } => panic!("只有行和列可以设置子项排列属性"),
        }
    }
    /// 仅用于行，指定宽度不足时的策略。
    pub fn collapse(mut self, v: Collapse) -> Self {
        let Self::Row { collapse, .. } = &mut self else {
            panic!("只有行可以设置 collapse")
        };
        *collapse = Some(v);
        self
    }
    /// 给定宽高比，按分配宽度推导高度。
    pub fn aspect_ratio(mut self, w: u32, h: u32) -> Self {
        self.props().aspect_ratio = Some([w, h]);
        self
    }
    /// 设置跨帧稳定的实例键。
    pub fn key(mut self, v: impl Into<String>) -> Self {
        self.props().key = Some(v.into());
        self
    }
    /// 设置宽度偏好。
    pub fn width(mut self, v: LayoutSize) -> Self {
        assert!(!matches!(v, LayoutSize::Vh(_)), "vh 仅用于高度");
        self.props().width = Some(v);
        self
    }
    /// 设置高度偏好。
    pub fn height(mut self, v: LayoutSize) -> Self {
        self.props().height = Some(v);
        self
    }
    /// 指定并排时的最小宽度。
    pub fn min_width(mut self, v: u32) -> Self {
        self.props().min_width = Some(v);
        self
    }
    /// 指定最小高度。
    pub fn min_height(mut self, v: u32) -> Self {
        self.props().min_height = Some(v);
        self
    }
    /// 设置宽度上限。
    pub fn max_width(mut self, v: u32) -> Self {
        self.props().max_width = Some(v);
        self
    }
    /// 设置可滚动视口的高度上限。
    pub fn max_height(mut self, v: u32) -> Self {
        self.props().max_height = Some(v);
        self
    }
    /// 设置行列子项间距。
    pub fn gap(mut self, v: impl Into<Spacing>) -> Self {
        self.container().gap = Some(v.into());
        self
    }
    /// 设置行列内边距。
    pub fn padding(mut self, v: impl Into<Spacing>) -> Self {
        self.container().padding = Some(v.into());
        self
    }
    /// 设置行列交叉轴对齐。
    pub fn align(mut self, v: Align) -> Self {
        self.container().align = Some(v);
        self
    }
    /// 设置行列主轴余白分配。
    pub fn justify(mut self, v: Justify) -> Self {
        self.container().justify = Some(v);
        self
    }
}
