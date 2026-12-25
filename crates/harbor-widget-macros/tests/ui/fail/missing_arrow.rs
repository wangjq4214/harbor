use harbor_widget::widgets::column::Column;
use harbor_widget::view;

fn main() {
    let _ = view! {  Column::new() } //~ ERROR expected `;`, found `}`
} //~| ERROR unexpected end of input, view! expected `;` or `=> { ... }` after the root expression
