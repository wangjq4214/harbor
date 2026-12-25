use harbor_widget::layout::Size;
use harbor_widget::widgets::column::Column;
use harbor_widget::widgets::sized_box::SizedBox;
use harbor_widget::view;

fn main() {
    let visible = true;
    let _ = view! {
        Column::new() => if visible { SizedBox::new(Size::new(1.0, 1.0)); } //~ ERROR view! expected `{ ... }` or a single child expression after `=>`
    };
}
