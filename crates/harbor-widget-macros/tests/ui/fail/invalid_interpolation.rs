use harbor_widget::widgets::column::Column;
use harbor_widget::widgets::sized_box::SizedBox;
use harbor_widget::{layout::Size, view};

fn main() {
    let _ = view! {
        Column::new() => {
            { SizedBox::new(Size::new(1.0, 1.0)) }
        } //~ ERROR unexpected end of input, view! expected `;` or `=> { ... }` after the child expression
    };
}
