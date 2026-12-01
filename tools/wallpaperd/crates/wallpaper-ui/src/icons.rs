use gpui::{Styled, rems};
pub use gpui_kit_assets::IconName as Icon;

pub fn icon(icon: Icon) -> gpui_component::Icon {
    gpui_component::Icon::new(icon)
        .size(rems(18.0 / 16.0))
        .flex_shrink_0()
}
