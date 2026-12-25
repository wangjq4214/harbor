use harbor_widget::{SizedBox, View, layout::Size};

fn main() {
    let _ = View::new(SizedBox::new(Size::ZERO).unwrap(), vec![], None); //~ ERROR[E0624] associated function `new` is private
}
