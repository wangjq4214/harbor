use harbor_widget::layout::Size;
use harbor_widget::view;
use harbor_widget::widgets::column::Column;
use harbor_widget::widgets::padding::Padding;
use harbor_widget::widgets::sized_box::SizedBox;
use harbor_widget::widgets::text_label::TextLabel;

pub fn main() {
    let items = ["one", "two"];
    let show = true;

    let _leaf_chain = view! {
        Padding::all(4.0) => SizedBox::width(120.0) => TextLabel::new("hello");
    };

    let _mixed_chain = view! {
        Padding::all(4.0)
            => SizedBox::width(240.0)
            => Column::new().gap(4.0) => {
                let heading = "Title";
                TextLabel::new(heading);
                Padding::all(2.0) => TextLabel::new("nested");
                for item in items {
                    let label = format!("item: {item}");
                    TextLabel::new(label);
                }
                if show {
                    let extra = Size::new(10.0, 20.0);
                    SizedBox::new(extra);
                }
            }
    };

    let _single_with_local = view! {
        Padding::all(4.0) => {
            let size = Size::new(10.0, 20.0);
            SizedBox::new(size);
        }
    };
}
