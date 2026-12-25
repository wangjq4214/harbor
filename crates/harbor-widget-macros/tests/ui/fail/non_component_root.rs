use harbor_widget::view;

fn main() {
    let not_a_component = 42u8;
    let _ = view! { not_a_component; }; //~ ERROR[E0277] u8: harbor_widget::construction::ResolveNode<harbor_widget::construction::PlainNode>
} //~| ERROR[E0277] u8: IntoChildView
