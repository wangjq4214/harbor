use harbor_widget::widgets::column::Column;
use harbor_widget::view;

fn main() {
    let _ = view! {  Column::new(); Column::new(); }; //~ ERROR view! no longer takes a context expression
}
