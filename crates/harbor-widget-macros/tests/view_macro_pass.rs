// Compile-pass tests from tests/ui/pass/*.rs bundled into one integration
// test binary so Cargo links harbor-widget once instead of 13 separate times.
#![allow(dead_code)]

#[path = "ui/pass/appearance_contracts.rs"]
mod appearance_contracts;
#[path = "ui/pass/chained_children.rs"]
mod chained_children;
#[allow(clippy::duplicate_mod)]
#[path = "ui/pass/child_capabilities.rs"]
mod child_capabilities;
#[path = "ui/pass/composable_button.rs"]
mod composable_button;
#[path = "ui/pass/composition_root_imports.rs"]
mod composition_root_imports;
#[allow(clippy::arc_with_non_send_sync)]
#[path = "ui/pass/external_surface.rs"]
mod external_surface;
#[allow(clippy::duplicate_mod, unused_parens)]
#[path = "ui/pass/fallible_nodes.rs"]
mod fallible_nodes;
#[path = "ui/pass/generated_name_shadowing.rs"]
mod generated_name_shadowing;
#[path = "ui/pass/local_control_api.rs"]
mod local_control_api;
#[path = "ui/pass/nested_control_flow.rs"]
mod nested_control_flow;
#[path = "ui/pass/notification_card_contracts.rs"]
mod notification_card_contracts;
#[path = "ui/pass/public_runtime_boundaries.rs"]
mod public_runtime_boundaries;
#[path = "ui/pass/rust_expression_forms.rs"]
mod rust_expression_forms;
#[path = "ui/pass/view_root.rs"]
mod view_root;

#[test]
fn pass_appearance_contracts() {
    appearance_contracts::main().expect("appearance_contracts failed");
}

#[test]
fn pass_chained_children() {
    chained_children::main();
}

#[test]
fn pass_child_capabilities() {
    child_capabilities::main();
}

#[test]
fn pass_composable_button() {
    composable_button::main();
}

#[test]
fn pass_composition_root_imports() {
    composition_root_imports::main();
}

#[test]
fn pass_external_surface() {
    external_surface::main();
}

#[test]
fn pass_fallible_nodes() {
    fallible_nodes::main();
}

#[test]
fn pass_generated_name_shadowing() {
    generated_name_shadowing::main();
}

#[test]
fn pass_local_control_api() {
    local_control_api::main();
}

#[test]
fn pass_nested_control_flow() {
    nested_control_flow::main();
}

#[test]
fn pass_notification_card_contracts() {
    notification_card_contracts::main();
}

#[test]
fn pass_public_runtime_boundaries() {
    public_runtime_boundaries::main();
}

#[test]
fn pass_rust_expression_forms() {
    rust_expression_forms::main();
}

#[test]
fn pass_view_root() {
    view_root::main();
}
