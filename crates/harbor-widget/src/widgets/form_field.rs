use crate::construction::{ChildConstructionError, Children, SingleChild, WithChildren};
use crate::layout::{CrossAxisAlignment, LayoutConfigError};
use crate::view::{BuildCx, Component, View};
use crate::widgets::{Column, text_label::TextLabel};

/// Vertical labeled form field container (`label` + input `child` + optional `supporting` caption).
#[derive(Clone)]
pub struct FormField {
    label: View,
    supporting: Option<View>,
    gap: f32,
    child: Option<View>,
}

impl FormField {
    pub fn new(label: impl crate::IntoChildView) -> Self {
        Self {
            label: label.into_child_view(),
            supporting: None,
            gap: 6.0,
            child: None,
        }
    }

    pub fn titled(title: impl Into<String>) -> Self {
        Self::new(TextLabel::new(title))
    }

    pub fn supporting(mut self, supporting: impl crate::IntoChildView) -> Self {
        self.supporting = Some(supporting.into_child_view());
        self
    }

    pub fn gap(mut self, gap: f32) -> Result<Self, LayoutConfigError> {
        crate::layout::configuration::validate_scalar("FormField.gap", gap)?;
        self.gap = gap;
        Ok(self)
    }

    pub fn child(mut self, child: impl crate::IntoChildView) -> Self {
        self.child = Some(child.into_child_view());
        self
    }
}

impl WithChildren for FormField {
    type Capability = SingleChild;

    fn with_children(mut self, children: Children) -> Result<Self, ChildConstructionError> {
        children.into_single("FormField", &mut self.child)?;
        Ok(self)
    }
}

impl Component for FormField {
    fn build(&self, _cx: &mut BuildCx) -> View {
        let label = self.label.clone();
        let child = self.child.clone();
        let supporting = self.supporting.clone();
        crate::view! {
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                .gap(self.gap)
                .expect("validated form field gap") => {
                label;
                if let Some(child) = child {
                    child;
                }
                if let Some(supporting) = supporting {
                    supporting;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use crate::scene::primitive::Primitive;
    use std::time::Instant;

    #[test]
    fn form_field_stacks_label_input_and_supporting_text() {
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(300, 160, 1.0));
        runtime.set_root(|_cx: &mut BuildCx| {
            crate::view! {
                FormField::titled("Name")
                    .supporting(TextLabel::new("Helper"))
                    .gap(6.0)
                    .unwrap() => {
                    TextLabel::new("Input");
                }
            }
        });
        runtime.update(Instant::now());
        let added = &runtime.pending_delta().unwrap().added;
        let ys: Vec<(&str, f32)> = added
            .iter()
            .filter_map(|item| match &item.primitive {
                Primitive::Text { text, origin, .. } => Some((text.as_ref(), origin.y)),
                _ => None,
            })
            .collect();
        assert_eq!(ys.len(), 3);
        assert_eq!(ys[0].0, "Name");
        assert_eq!(ys[1].0, "Input");
        assert_eq!(ys[2].0, "Helper");
        assert!(ys[0].1 < ys[1].1 && ys[1].1 < ys[2].1);
    }
}
