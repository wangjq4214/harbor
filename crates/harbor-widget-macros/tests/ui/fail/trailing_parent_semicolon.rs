use harbor_widget::widgets::column::Column;
use harbor_widget::view;

fn main() {
    let _ = view! {  Column::new() => {}; }; //~ ERROR view! parent roots do not take a trailing `;`
}
