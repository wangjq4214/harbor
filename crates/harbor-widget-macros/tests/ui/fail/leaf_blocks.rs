use harbor_widget::widgets::text_label::TextLabel;
use harbor_widget::{Column, ComponentExt, Icon, IconButton, LucideIcon, view};
fn leaf() -> TextLabel {
    TextLabel::new("leaf")
}
fn main() {
    let _ = view! { leaf() => {} }; //~ ERROR[E0277] TextLabel: WithChildren
    let _ = view! { leaf() => { leaf(); } }; //~ ERROR[E0277] TextLabel: WithChildren
    let _ = view! { Icon::new(LucideIcon::X) => { for _ in 0..2 { leaf(); } } }; //~ ERROR[E0277] harbor_widget::Icon: WithChildren
    let _ =
        view! { Column::new() => { IconButton::new(LucideIcon::X, "Close").keyed("leaf") => {} } }; //~ ERROR[E0277] IconButton: WithChildren
}
