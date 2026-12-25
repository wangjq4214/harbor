use harbor_widget::widgets::text_label::TextLabel;
use harbor_widget::{Column, SizedBox, view};
fn main() {
    let _ = view! { SizedBox::width(10.0) => { //~ ERROR[E0277] SingleChild: AcceptsChildCount<2>
        TextLabel::new("a"); TextLabel::new("b");
    }};
    let _ = view! { Column::new() => { //~ ERROR[E0277] SingleChild: AcceptsChildCount<2>
        Ok::<_, &str>(SizedBox::height(20.0).unwrap()) => {
            TextLabel::new("a"); TextLabel::new("b");
        }
    }};
}
