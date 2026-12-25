use harbor_widget::widgets::column::Column;
use harbor_widget::view;

fn main() {
    let _ = view! {
        Column::new() => {
            if true {}; //~ ERROR view! control-flow child does not take a trailing `;`
        }
    };
}
