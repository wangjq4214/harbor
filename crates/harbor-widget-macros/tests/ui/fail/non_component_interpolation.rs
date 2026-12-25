use harbor_widget::widgets::column::Column;
use harbor_widget::view;

fn main() {
    let _ = view! { //~ ERROR[E0277] (): IntoChildView
        Column::new() => {
            { let _value = 42usize; }; //~ ERROR[E0277] (): harbor_widget::construction::ResolveNode<harbor_widget::construction::PlainNode>
        }
    };
}
