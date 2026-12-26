#![cfg(feature = "winit")]

use harbor_widget::effects::{ControlFlowEffect, ExternalInvalidation, RuntimeEffects};
use harbor_widget::input::event::{
    Key as WidgetKey, KeyboardEvent, Modifiers, PointerButton, PointerEvent, PointerPhase, UiEvent,
};
use harbor_widget::layout::Point;
use harbor_widget::runtime::Runtime;
use harbor_widget::scene::primitive::ExternalDrawId;
use harbor_widget::widgets::button::Button;
use harbor_widget::widgets::external_surface::ExternalSurface;
use harbor_widget::widgets::sized_box::SizedBox;
use harbor_widget::winit::{WindowPresenter, WinitAdapter};
use harbor_widget::{ConstrainedBox, ScrollController, ScrollView, layout::Size};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, Touch, TouchPhase, WindowEvent};
use winit::keyboard::{Key, ModifiersState};

fn external_surface_runtime(draw_id: u64) -> Runtime {
    let mut runtime = Runtime::new();
    runtime.set_root(ExternalSurface::new(draw_id));
    runtime.update(Instant::now());
    assert!(runtime.focus_first_focusable());
    runtime.drain_external_input();
    runtime
}

#[test]
fn should_route_wheel_invalidation_as_a_handled_redraw_effect() {
    // Arrange
    let offset = ScrollController::new();
    let mut runtime = Runtime::new();
    runtime.set_root(
        ConstrainedBox::new()
            .max_width(200.0)
            .max_height(200.0)
            .child(
                ScrollView::new()
                    .controller(offset.clone())
                    .child(SizedBox::new(Size::new(200.0, 400.0)).unwrap()),
            ),
    );
    runtime.update(Instant::now());
    offset.jump_to(80.0);
    runtime.update(Instant::now());
    let mut adapter = WinitAdapter::new();

    // Act
    let outcome = adapter.handle_event(
        &mut runtime,
        &WindowEvent::MouseWheel {
            device_id: winit::event::DeviceId::dummy(),
            delta: MouseScrollDelta::LineDelta(0.0, 1.0),
            phase: winit::event::TouchPhase::Moved,
        },
    );

    // Assert
    assert!(outcome.is_handled());
    assert!(outcome.effects.request_redraw);
    assert!(offset.requested_offset() < 80.0 && offset.requested_offset() > 0.0);
}

#[test]
fn should_quarantine_stale_release_until_a_fresh_pointer_down() {
    // Arrange
    let clicked = Arc::new(AtomicBool::new(false));
    let clicked_clone = Arc::clone(&clicked);
    let mut runtime = Runtime::new();
    runtime.set_root(Button::text("OK").on_click(move |_| {
        clicked_clone.store(true, Ordering::SeqCst);
    }));
    runtime.update(Instant::now());
    let mut adapter = WinitAdapter::new();
    let cursor = WindowEvent::CursorMoved {
        device_id: winit::event::DeviceId::dummy(),
        position: PhysicalPosition::new(4.0, 4.0),
    };
    let down = WindowEvent::MouseInput {
        device_id: winit::event::DeviceId::dummy(),
        state: ElementState::Pressed,
        button: MouseButton::Left,
    };
    let up = WindowEvent::MouseInput {
        device_id: winit::event::DeviceId::dummy(),
        state: ElementState::Released,
        button: MouseButton::Left,
    };

    // Act: cancel the capture, then offer the stale release.
    adapter.handle_event(&mut runtime, &cursor);
    adapter.handle_event(&mut runtime, &down);
    adapter.handle_event(&mut runtime, &WindowEvent::Focused(false));
    let stale_up = adapter.handle_event(&mut runtime, &up);

    // Assert: stale release is handled without activating the button.
    assert!(stale_up.is_handled());
    assert!(!stale_up.effects.request_redraw);
    assert!(!clicked.load(Ordering::SeqCst));

    // A fresh down starts a new capture and restores normal click behavior.
    adapter.handle_event(&mut runtime, &cursor);
    adapter.handle_event(&mut runtime, &down);
    adapter.handle_event(&mut runtime, &up);
    assert!(clicked.load(Ordering::SeqCst));
}

#[test]
fn host_quarantine_cancels_existing_capture_and_blocks_modal_pointer_sequences() {
    let clicked = Arc::new(AtomicBool::new(false));
    let clicked_clone = Arc::clone(&clicked);
    let mut runtime = Runtime::new();
    runtime.set_root(Button::text("OK").on_click(move |_| {
        clicked_clone.store(true, Ordering::SeqCst);
    }));
    runtime.update(Instant::now());
    let mut adapter = WinitAdapter::new();
    let cursor = WindowEvent::CursorMoved {
        device_id: winit::event::DeviceId::dummy(),
        position: PhysicalPosition::new(4.0, 4.0),
    };
    let down = WindowEvent::MouseInput {
        device_id: winit::event::DeviceId::dummy(),
        state: ElementState::Pressed,
        button: MouseButton::Left,
    };
    let up = WindowEvent::MouseInput {
        device_id: winit::event::DeviceId::dummy(),
        state: ElementState::Released,
        button: MouseButton::Left,
    };

    adapter.handle_event(&mut runtime, &cursor);
    adapter.quarantine_blocked_pointer_event(&down);
    let stale_modal_up = adapter.handle_event(&mut runtime, &up);
    assert!(stale_modal_up.is_handled());
    assert!(!clicked.load(Ordering::SeqCst));

    adapter.handle_event(&mut runtime, &down);
    assert!(runtime.input().captor(0).is_some());
    adapter.quarantine_active_pointers();
    runtime.cancel_pointer_captures(Point::ZERO);
    let stale_after_modal_open = adapter.handle_event(&mut runtime, &up);
    assert!(stale_after_modal_open.is_handled());
    assert!(runtime.input().captor(0).is_none());
    assert!(!clicked.load(Ordering::SeqCst));
}

#[test]
fn host_quarantine_blocks_touch_started_behind_a_modal_gate() {
    let clicked = Arc::new(AtomicBool::new(false));
    let clicked_clone = Arc::clone(&clicked);
    let mut runtime = Runtime::new();
    runtime.set_root(Button::text("OK").on_click(move |_| {
        clicked_clone.store(true, Ordering::SeqCst);
    }));
    runtime.update(Instant::now());
    let mut adapter = WinitAdapter::new();
    let touch = |phase| {
        WindowEvent::Touch(Touch {
            device_id: winit::event::DeviceId::dummy(),
            phase,
            location: PhysicalPosition::new(4.0, 4.0),
            force: None,
            id: 7,
        })
    };

    adapter.quarantine_blocked_pointer_event(&touch(TouchPhase::Started));
    let stale_end = adapter.handle_event(&mut runtime, &touch(TouchPhase::Ended));
    assert!(stale_end.is_handled());
    assert!(runtime.input().focused().is_none());
    assert!(!clicked.load(Ordering::SeqCst));
}

#[test]
fn stale_release_for_canceled_mouse_button_cannot_end_fresh_capture() {
    let clicked = Arc::new(AtomicBool::new(false));
    let clicked_clone = Arc::clone(&clicked);
    let mut runtime = Runtime::new();
    runtime.set_root(Button::text("OK").on_click(move |_| {
        clicked_clone.store(true, Ordering::SeqCst);
    }));
    runtime.update(Instant::now());
    let mut adapter = WinitAdapter::new();
    let cursor = WindowEvent::CursorMoved {
        device_id: winit::event::DeviceId::dummy(),
        position: PhysicalPosition::new(4.0, 4.0),
    };
    let mouse_input = |state, button| WindowEvent::MouseInput {
        device_id: winit::event::DeviceId::dummy(),
        state,
        button,
    };

    adapter.handle_event(&mut runtime, &cursor);
    adapter.handle_event(
        &mut runtime,
        &mouse_input(ElementState::Pressed, MouseButton::Left),
    );
    adapter.handle_event(&mut runtime, &WindowEvent::Focused(false));

    // Non-primary presses remain ignored after focus-loss quarantine.
    adapter.handle_event(
        &mut runtime,
        &mouse_input(ElementState::Pressed, MouseButton::Right),
    );
    let stale_left = adapter.handle_event(
        &mut runtime,
        &mouse_input(ElementState::Released, MouseButton::Left),
    );
    assert!(stale_left.is_handled());
    assert!(!clicked.load(Ordering::SeqCst));

    adapter.handle_event(
        &mut runtime,
        &mouse_input(ElementState::Released, MouseButton::Right),
    );
    assert!(!clicked.load(Ordering::SeqCst));
}

#[test]
fn unsupported_mouse_release_stays_unhandled_during_quarantine() {
    let mut adapter = WinitAdapter::new();
    let mut runtime = Runtime::new();

    adapter.handle_event(&mut runtime, &WindowEvent::Focused(false));
    let outcome = adapter.handle_event(
        &mut runtime,
        &WindowEvent::MouseInput {
            device_id: winit::event::DeviceId::dummy(),
            state: ElementState::Released,
            button: MouseButton::Other(8),
        },
    );

    assert!(!outcome.is_handled());
    assert!(outcome.effects.is_noop());
}

#[test]
fn should_not_request_redraw_when_wheel_is_clamped_at_scroll_boundary() {
    // Arrange
    let offset = ScrollController::new();
    let mut runtime = Runtime::new();
    runtime.set_root(
        ConstrainedBox::new()
            .max_width(200.0)
            .max_height(200.0)
            .child(
                ScrollView::new()
                    .controller(offset.clone())
                    .child(SizedBox::new(Size::new(200.0, 20.0)).unwrap()),
            ),
    );
    runtime.update(Instant::now());
    let mut adapter = WinitAdapter::new();

    // Act
    let outcome = adapter.handle_event(
        &mut runtime,
        &WindowEvent::MouseWheel {
            device_id: winit::event::DeviceId::dummy(),
            delta: MouseScrollDelta::LineDelta(0.0, -1.0),
            phase: winit::event::TouchPhase::Moved,
        },
    );

    // Assert
    assert!(outcome.is_handled());
    assert!(!outcome.effects.request_redraw);
    assert_eq!(offset.requested_offset(), 0.0);
}

#[test]
fn should_keep_window_scale_modifiers_and_external_input_isolated() {
    // Arrange
    let mut first_runtime = external_surface_runtime(101);
    let mut second_runtime = external_surface_runtime(202);
    let mut first_adapter = WinitAdapter::new();
    let mut second_adapter = WinitAdapter::new();
    first_adapter.set_scale_factor(2.0);
    first_adapter.handle_event(
        &mut first_runtime,
        &WindowEvent::ModifiersChanged(ModifiersState::SHIFT.into()),
    );

    // Act
    for (adapter, runtime) in [
        (&mut first_adapter, &mut first_runtime),
        (&mut second_adapter, &mut second_runtime),
    ] {
        adapter.handle_event(
            runtime,
            &WindowEvent::CursorMoved {
                device_id: winit::event::DeviceId::dummy(),
                position: PhysicalPosition::new(20.0, 10.0),
            },
        );
        adapter.handle_keyboard_input(
            runtime,
            &Key::Character("x".into()),
            ElementState::Pressed,
            winit::keyboard::KeyLocation::Standard,
        );
    }

    // Assert
    assert_eq!(
        first_runtime.drain_external_input(),
        vec![
            (
                ExternalDrawId::new(101),
                UiEvent::Pointer(
                    PointerEvent::new(
                        Point::new(10.0, 5.0),
                        PointerPhase::Move,
                        PointerButton::Left,
                        0,
                    )
                    .with_modifiers(Modifiers {
                        shift: true,
                        ..Modifiers::default()
                    }),
                ),
            ),
            (
                ExternalDrawId::new(101),
                UiEvent::Keyboard(KeyboardEvent::key_down(
                    WidgetKey::Character('x'),
                    Modifiers {
                        shift: true,
                        ..Modifiers::default()
                    },
                )),
            ),
        ]
    );
    assert_eq!(
        second_runtime.drain_external_input(),
        vec![
            (
                ExternalDrawId::new(202),
                UiEvent::Pointer(PointerEvent::new(
                    Point::new(20.0, 10.0),
                    PointerPhase::Move,
                    PointerButton::Left,
                    0,
                )),
            ),
            (
                ExternalDrawId::new(202),
                UiEvent::Keyboard(KeyboardEvent::key_down(
                    WidgetKey::Character('x'),
                    Modifiers::default(),
                )),
            ),
        ]
    );
}

#[test]
fn should_reset_modifiers_for_keyboard_input_after_focus_loss() {
    // Arrange
    let mut runtime = external_surface_runtime(303);
    let mut adapter = WinitAdapter::new();
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::ModifiersChanged(ModifiersState::CONTROL.into()),
    );
    adapter.handle_event(&mut runtime, &WindowEvent::Focused(false));
    runtime.drain_external_input();

    // Act
    let outcome = adapter.handle_keyboard_input(
        &mut runtime,
        &Key::Character("x".into()),
        ElementState::Pressed,
        winit::keyboard::KeyLocation::Standard,
    );

    // Assert
    assert!(outcome.is_handled());
    assert_eq!(
        runtime.drain_external_input(),
        vec![(
            ExternalDrawId::new(303),
            UiEvent::Keyboard(KeyboardEvent::key_down(
                WidgetKey::Character('x'),
                Modifiers::default(),
            )),
        ),]
    );
}

#[test]
fn should_quarantine_stale_touch_end_until_a_fresh_touch_down() {
    // Arrange
    let clicks = Arc::new(AtomicUsize::new(0));
    let clicks_clone = Arc::clone(&clicks);
    let mut runtime = Runtime::new();
    runtime.set_root(Button::text("OK").on_click(move |_| {
        clicks_clone.fetch_add(1, Ordering::SeqCst);
    }));
    runtime.update(Instant::now());
    let mut adapter = WinitAdapter::new();
    let touch = |phase, id| {
        WindowEvent::Touch(Touch {
            device_id: winit::event::DeviceId::dummy(),
            phase,
            location: PhysicalPosition::new(4.0, 4.0),
            force: None,
            id,
        })
    };

    // Act: focus loss cancels the active contact; its end is stale.
    adapter.handle_event(&mut runtime, &touch(TouchPhase::Started, 41));
    adapter.handle_event(&mut runtime, &WindowEvent::Focused(false));
    let stale_end = adapter.handle_event(&mut runtime, &touch(TouchPhase::Ended, 41));

    // Assert: the stale end is consumed without activation.
    assert!(stale_end.is_handled());
    assert_eq!(clicks.load(Ordering::SeqCst), 0);

    // A new Down exits quarantine and permits a complete new click.
    adapter.handle_event(&mut runtime, &touch(TouchPhase::Started, 42));
    adapter.handle_event(&mut runtime, &touch(TouchPhase::Ended, 42));
    assert_eq!(clicks.load(Ordering::SeqCst), 1);
}

#[test]
fn should_request_redraw_when_programmatic_focus_changes() {
    // Arrange
    let mut runtime = Runtime::new();
    runtime.set_root(Button::text("OK"));
    runtime.update(Instant::now());
    let root_id = runtime.root_id().expect("button root");

    // Act
    runtime.set_focus(root_id);
    let gained = runtime.update(Instant::now());
    runtime.clear_focus();
    let lost = runtime.update(Instant::now());

    // Assert
    assert_eq!(runtime.input().focused(), None);
    assert!(gained.request_redraw);
    assert!(lost.request_redraw);
}

#[test]
fn programmatic_focus_events_and_effects_stay_with_the_owning_runtime() {
    let mut owner = external_surface_runtime(601);
    let mut other = external_surface_runtime(602);
    let owner_id = owner.root_id().expect("owner root");

    owner.clear_focus();
    assert!(owner.take_pending_effects().request_redraw);
    assert!(
        owner
            .drain_external_input()
            .iter()
            .any(|(_, event)| matches!(
                event,
                UiEvent::Focus(harbor_widget::input::event::FocusEvent::Lost)
            ))
    );
    assert!(other.drain_external_input().is_empty());

    owner.set_focus(owner_id);
    assert!(owner.take_pending_effects().request_redraw);
    assert!(
        owner
            .drain_external_input()
            .iter()
            .any(|(_, event)| matches!(
                event,
                UiEvent::Focus(harbor_widget::input::event::FocusEvent::Gained)
            ))
    );
    assert!(other.drain_external_input().is_empty());
}

#[test]
fn mixed_mouse_and_touch_quarantine_is_scoped_to_each_pointer_source() {
    let touch = |phase, id| {
        WindowEvent::Touch(Touch {
            device_id: winit::event::DeviceId::dummy(),
            phase,
            location: PhysicalPosition::new(4.0, 4.0),
            force: None,
            id,
        })
    };

    // A fresh mouse press must not release a quarantined touch contact.
    let mut touch_runtime = external_surface_runtime(603);
    let mut touch_adapter = WinitAdapter::new();
    touch_adapter.handle_event(&mut touch_runtime, &touch(TouchPhase::Started, 41));
    touch_runtime.drain_external_input();
    touch_adapter.handle_event(&mut touch_runtime, &WindowEvent::Focused(false));
    touch_runtime.drain_external_input();
    touch_adapter.handle_event(
        &mut touch_runtime,
        &WindowEvent::MouseInput {
            device_id: winit::event::DeviceId::dummy(),
            state: ElementState::Pressed,
            button: MouseButton::Left,
        },
    );
    touch_runtime.drain_external_input();
    touch_adapter.handle_event(&mut touch_runtime, &touch(TouchPhase::Ended, 41));
    assert!(touch_runtime.drain_external_input().is_empty());
    touch_adapter.handle_event(&mut touch_runtime, &touch(TouchPhase::Cancelled, 41));
    assert!(touch_runtime.drain_external_input().is_empty());

    // A fresh contact from the same source exits only that source's
    // quarantine and retains the normal Down -> Up behavior.
    touch_adapter.handle_event(&mut touch_runtime, &touch(TouchPhase::Started, 41));
    touch_runtime.drain_external_input();
    touch_adapter.handle_event(&mut touch_runtime, &touch(TouchPhase::Ended, 41));
    assert!(!touch_runtime.drain_external_input().is_empty());

    // A fresh contact must not release a quarantined mouse button. The fresh
    // touch still receives its complete Down -> Up sequence.
    let mut mouse_runtime = external_surface_runtime(604);
    let mut mouse_adapter = WinitAdapter::new();
    mouse_adapter.handle_event(
        &mut mouse_runtime,
        &WindowEvent::MouseInput {
            device_id: winit::event::DeviceId::dummy(),
            state: ElementState::Pressed,
            button: MouseButton::Left,
        },
    );
    mouse_adapter.handle_event(&mut mouse_runtime, &touch(TouchPhase::Started, 42));
    mouse_runtime.drain_external_input();
    mouse_adapter.handle_event(&mut mouse_runtime, &WindowEvent::Focused(false));
    mouse_runtime.drain_external_input();

    mouse_adapter.handle_event(&mut mouse_runtime, &touch(TouchPhase::Started, 43));
    mouse_runtime.drain_external_input();
    mouse_adapter.handle_event(
        &mut mouse_runtime,
        &WindowEvent::MouseInput {
            device_id: winit::event::DeviceId::dummy(),
            state: ElementState::Released,
            button: MouseButton::Left,
        },
    );
    assert!(mouse_runtime.drain_external_input().is_empty());

    mouse_adapter.handle_event(&mut mouse_runtime, &touch(TouchPhase::Ended, 43));
    let fresh_touch_events = mouse_runtime.drain_external_input();
    assert!(fresh_touch_events.iter().any(|(_, event)| matches!(
        event,
        UiEvent::Pointer(pointer) if pointer.phase == PointerPhase::Up
    )));
    mouse_adapter.handle_event(&mut mouse_runtime, &touch(TouchPhase::Ended, 42));
    assert!(mouse_runtime.drain_external_input().is_empty());
    mouse_adapter.handle_event(&mut mouse_runtime, &touch(TouchPhase::Cancelled, 42));
    assert!(mouse_runtime.drain_external_input().is_empty());
}

#[test]
fn should_consume_programmatic_focus_redraw_effect_once_at_runtime_boundary() {
    // Arrange: focus changes are made while the runtime is otherwise idle.
    let mut runtime = Runtime::new();
    runtime.set_root(Button::text("OK"));
    runtime.update(Instant::now());
    let root_id = runtime.root_id().expect("button root");

    // Act: the host consumes the immediate pending effect, then the runtime
    // update consumes any dirty-tree work without duplicating that effect.
    runtime.set_focus(root_id);
    let host_effects = runtime.take_pending_effects();
    let update_effects = runtime.update(Instant::now());
    let idle_effects = runtime.update(Instant::now());

    // Assert: the owning host sees the redraw request, and no later idle turn
    // repeats it merely because the programmatic focus event was delivered.
    assert!(host_effects.request_redraw);
    assert!(update_effects.request_redraw);
    assert!(!idle_effects.request_redraw);
}

#[test]
fn should_quarantine_each_supported_mouse_release_without_claiming_unsupported_buttons() {
    // Arrange: both supported buttons are held when the window loses focus.
    let mut runtime = external_surface_runtime(605);
    let mut adapter = WinitAdapter::new();
    let mouse_input = |state, button| WindowEvent::MouseInput {
        device_id: winit::event::DeviceId::dummy(),
        state,
        button,
    };
    adapter.handle_event(
        &mut runtime,
        &mouse_input(ElementState::Pressed, MouseButton::Left),
    );
    adapter.handle_event(
        &mut runtime,
        &mouse_input(ElementState::Pressed, MouseButton::Right),
    );
    adapter.handle_event(&mut runtime, &WindowEvent::Focused(false));
    runtime.drain_external_input();

    // Act: an unsupported release remains outside the adapter's quarantine,
    // while each supported stale release is consumed independently.
    let unsupported = adapter.handle_event(
        &mut runtime,
        &mouse_input(ElementState::Released, MouseButton::Other(99)),
    );
    let stale_left = adapter.handle_event(
        &mut runtime,
        &mouse_input(ElementState::Released, MouseButton::Left),
    );
    let stale_right = adapter.handle_event(
        &mut runtime,
        &mouse_input(ElementState::Released, MouseButton::Right),
    );

    // Assert: quarantine is per supported button and does not turn an
    // otherwise unsupported native event into a handled event.
    assert!(!unsupported.is_handled());
    assert!(unsupported.effects.is_noop());
    assert!(stale_left.is_handled());
    assert!(stale_left.effects.is_noop());
    assert!(stale_right.is_handled());
    assert!(stale_right.effects.is_noop());
    assert!(runtime.drain_external_input().is_empty());
}

fn focused_button_runtime() -> Runtime {
    let mut runtime = Runtime::new();
    runtime.set_root(Button::text("OK"));
    runtime.update(Instant::now());
    assert!(runtime.focus_first_focusable());
    assert!(runtime.take_pending_effects().request_redraw);
    runtime.update(Instant::now());
    runtime
}

#[test]
fn main_and_confirmation_focus_redraw_effects_are_owned_by_their_runtimes() {
    // Arrange: model the main and confirmation windows with independent
    // Runtime/adapter pairs, including their initial focus lifecycle.
    let mut main_runtime = focused_button_runtime();
    let mut confirmation_runtime = focused_button_runtime();
    let mut main_adapter = WinitAdapter::new();
    let mut confirmation_adapter = WinitAdapter::new();

    // Act: deliver focus loss to each native-window boundary independently.
    let main_loss = main_adapter.handle_event(&mut main_runtime, &WindowEvent::Focused(false));
    let confirmation_loss =
        confirmation_adapter.handle_event(&mut confirmation_runtime, &WindowEvent::Focused(false));

    // Assert: each focus transition produces a redraw for its owner only.
    assert!(main_loss.is_handled());
    assert!(main_loss.effects.request_redraw);
    assert!(confirmation_loss.is_handled());
    assert!(confirmation_loss.effects.request_redraw);
    assert_eq!(main_runtime.input().focused(), main_runtime.root_id());
    assert_eq!(
        confirmation_runtime.input().focused(),
        confirmation_runtime.root_id()
    );

    let main_update = main_runtime.update(Instant::now());
    let confirmation_update = confirmation_runtime.update(Instant::now());
    assert!(main_update.request_redraw);
    assert!(confirmation_update.request_redraw);
    assert!(!main_runtime.update(Instant::now()).request_redraw);
    assert!(!confirmation_runtime.update(Instant::now()).request_redraw);
}

#[test]
fn lifecycle_update_consumes_focus_effects_before_the_next_encode_turn() {
    // Arrange: both initial layout and focus setup have completed.
    let mut runtime = focused_button_runtime();
    let root_id = runtime.root_id().expect("button root");

    // Act: clear focus, consume the immediate host effect, then run the
    // update turn that precedes encoding the next frame.
    runtime.clear_focus();
    let host_effects = runtime.take_pending_effects();
    let update_effects = runtime.update(Instant::now());
    let idle_effects = runtime.update(Instant::now());

    // Assert: the lifecycle boundary preserves the transition once, then
    // returns to idle; restoring focus repeats the same owner-local handoff.
    assert!(host_effects.request_redraw);
    assert!(update_effects.request_redraw);
    assert!(!idle_effects.request_redraw);
    runtime.set_focus(root_id);
    assert!(runtime.take_pending_effects().request_redraw);
    assert!(runtime.update(Instant::now()).request_redraw);
    assert!(!runtime.update(Instant::now()).request_redraw);
}

#[test]
fn adapter_scheduler_coalesces_external_wake_frame_lifecycle_and_idle_wait() {
    // Arrange: a rooted runtime with an independent adapter-owned scheduler.
    let mut runtime = Runtime::new();
    runtime.set_root(SizedBox::new(harbor_widget::layout::Size::new(20.0, 20.0)).unwrap());
    assert!(runtime.update(Instant::now()).request_redraw);
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let now = Instant::now();

    // Act / Assert: host external wake requests one edge; repeats coalesce.
    let first = presenter.invalidate_external(&mut runtime, ExternalInvalidation::new());
    let second = presenter.invalidate_external(&mut runtime, ExternalInvalidation::new());
    assert!(first.request_redraw);
    assert!(!second.request_redraw);

    // Frame start consumes dirty update redraw without requesting another edge.
    let started = presenter.redraw_requested(&mut runtime, now);
    assert!(!started.request_redraw);

    // Idle with no pending work returns Wait and no redraw.
    let idle = presenter.about_to_wait(&mut runtime, now, None);
    assert!(!idle.request_redraw);
    assert_eq!(idle.control_flow, Some(ControlFlowEffect::Wait));

    // Active animation completion may request one continuation and keep Poll.
    let _ = presenter.fold_effects(RuntimeEffects {
        control_flow: Some(ControlFlowEffect::Poll),
        ..RuntimeEffects::default()
    });
    let completed = presenter.frame_completed(now);
    assert!(completed.request_redraw);
    assert_eq!(completed.control_flow, Some(ControlFlowEffect::Poll));

    // Due deadline requests one frame and never returns a past WaitUntil.
    let past = now - Duration::from_millis(1);
    let mut deadline_presenter = WindowPresenter::new(800, 600, 1.0);
    let mut deadline_runtime = Runtime::new();
    deadline_runtime.set_root(SizedBox::new(harbor_widget::layout::Size::new(10.0, 10.0)).unwrap());
    let _ = deadline_runtime.update(now);
    let _ = deadline_presenter.fold_effects(RuntimeEffects {
        control_flow: Some(ControlFlowEffect::WaitUntil(past)),
        ..RuntimeEffects::default()
    });
    let due = deadline_presenter.about_to_wait(&mut deadline_runtime, now, None);
    assert!(due.request_redraw);
    assert_eq!(due.control_flow, Some(ControlFlowEffect::Wait));

    // Independent presenters do not suppress each other's redraw edges.
    let mut other_runtime = Runtime::new();
    other_runtime.set_root(SizedBox::new(harbor_widget::layout::Size::new(8.0, 8.0)).unwrap());
    let _ = other_runtime.update(now);
    let mut other = WindowPresenter::new(800, 600, 1.0);
    // Clear the continuation edge left by frame_completed before asserting isolation.
    let _ = presenter.redraw_requested(&mut runtime, now);
    assert!(
        presenter
            .invalidate_external(&mut runtime, ExternalInvalidation::new())
            .request_redraw
    );
    assert!(
        other
            .invalidate_external(&mut other_runtime, ExternalInvalidation::new())
            .request_redraw
    );
}

#[test]
fn should_not_request_redraw_when_external_invalidation_has_no_root() {
    // Arrange
    let mut runtime = Runtime::new();
    let mut presenter = WindowPresenter::new(800, 600, 1.0);

    // Act
    let effects = presenter.invalidate_external(&mut runtime, ExternalInvalidation::new());

    // Assert
    assert!(!effects.request_redraw);
    assert!(effects.is_noop());
}

#[test]
fn should_preserve_host_deadline_when_due_runtime_deadline_schedules_redraw() {
    // Arrange: fold a past WaitUntil into scheduler state, then leave a dirty
    // Fiber that would otherwise re-emit control flow through merge.
    let mut runtime = Runtime::new();
    runtime.set_root(SizedBox::new(harbor_widget::layout::Size::new(20.0, 20.0)).unwrap());
    let _ = runtime.update(Instant::now());
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let now = Instant::now();
    let past = now - Duration::from_millis(5);
    let host = now + Duration::from_secs(2);
    let _ = presenter.fold_effects(RuntimeEffects {
        control_flow: Some(ControlFlowEffect::WaitUntil(past)),
        ..RuntimeEffects::default()
    });
    // Mark dirty so the idle update produces work without a fresh CF from runtime.
    let _ = runtime.invalidate_external(ExternalInvalidation::new());

    // Act
    let effects = presenter.about_to_wait(&mut runtime, now, Some(host));

    // Assert: the due runtime deadline requests one edge, is consumed, and
    // leaves the future host deadline as the next normalized wait target.
    assert!(effects.request_redraw);
    assert_eq!(
        effects.control_flow,
        Some(ControlFlowEffect::WaitUntil(host))
    );
}

#[test]
fn should_honor_host_deadline_when_adapter_is_idle() {
    // Arrange
    let mut runtime = Runtime::new();
    runtime.set_root(SizedBox::new(harbor_widget::layout::Size::new(16.0, 16.0)).unwrap());
    let now = Instant::now();
    assert!(runtime.update(now).request_redraw);
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let host = now + Duration::from_secs(2);

    // Act
    let effects = presenter.about_to_wait(&mut runtime, now, Some(host));

    // Assert
    assert!(!effects.request_redraw);
    assert_eq!(
        effects.control_flow,
        Some(ControlFlowEffect::WaitUntil(host))
    );
}

#[test]
fn suspended_presenter_preserves_host_wakes_and_cross_window_waits() {
    use harbor_widget::scene::primitive::{ExternalScheduleDemand, ExternalScheduleFn};

    let now = Instant::now();
    let runtime_deadline = now + Duration::from_secs(3);
    let host_deadline = now + Duration::from_secs(2);
    let secondary_deadline = now + Duration::from_secs(1);
    let schedule: Arc<ExternalScheduleFn> = Arc::new(move |_, _| ExternalScheduleDemand {
        deadline: Some(runtime_deadline),
        ordinary_present_eligible: false,
        ..ExternalScheduleDemand::empty()
    });
    let mut runtime = Runtime::new();
    runtime.set_root(ExternalSurface::new(42).schedule_with(schedule));
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let mut adapter = WinitAdapter::new();
    // Use the adapter's real zero-size transition, not only a scheduler flag.
    presenter.handle_event(
        &mut adapter,
        &mut runtime,
        &WindowEvent::Resized(winit::dpi::PhysicalSize::new(0, 0)),
    );
    for deadline in [Some(host_deadline), None, Some(now), Some(now)] {
        let idle = presenter.about_to_wait(&mut runtime, now, deadline);
        assert!(!idle.request_redraw);
        assert!(!idle.force_present);
        assert!(idle.has_deferred_externals);
        let expected = deadline
            .filter(|at| *at > now)
            .map(ControlFlowEffect::WaitUntil)
            .unwrap_or(ControlFlowEffect::Wait);
        assert_eq!(idle.control_flow, Some(expected));
    }

    let mut secondary_runtime = Runtime::new();
    let mut secondary = WindowPresenter::new(400, 300, 1.0);
    secondary.set_drawable(false);
    let primary_wait = presenter
        .about_to_wait(&mut runtime, now, Some(host_deadline))
        .control_flow
        .unwrap();
    let secondary_wait = secondary
        .about_to_wait(&mut secondary_runtime, now, Some(secondary_deadline))
        .control_flow
        .unwrap();
    assert_eq!(
        primary_wait.arbitrate(secondary_wait),
        ControlFlowEffect::WaitUntil(secondary_deadline)
    );
    assert_eq!(
        secondary_wait.arbitrate(primary_wait),
        ControlFlowEffect::WaitUntil(secondary_deadline)
    );
    // Application business timers remain independently arbitrated.
    let business_wait = ControlFlowEffect::WaitUntil(now + Duration::from_millis(100));
    assert_eq!(
        primary_wait
            .arbitrate(secondary_wait)
            .arbitrate(business_wait),
        business_wait
    );

    let restored = presenter.handle_event(
        &mut adapter,
        &mut runtime,
        &WindowEvent::Resized(winit::dpi::PhysicalSize::new(800, 600)),
    );
    assert!(restored.effects.request_redraw);
    assert!(restored.effects.force_present);
    let idle = presenter.about_to_wait(&mut runtime, now, Some(host_deadline));
    assert!(!idle.request_redraw);
    // Recovery wins while drawable; the Runtime deadline remains independently supplied.
    assert_eq!(
        idle.control_flow,
        Some(ControlFlowEffect::WaitUntil(
            now + Duration::from_millis(100)
        ))
    );
}

#[test]
fn should_request_redraw_when_idle_turn_finds_dirty_fiber() {
    // Arrange — set_root dirties the tree; no update yet.
    let mut runtime = Runtime::new();
    runtime.set_root(SizedBox::new(harbor_widget::layout::Size::new(12.0, 12.0)).unwrap());
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let now = Instant::now();

    // Act
    let effects = presenter.about_to_wait(&mut runtime, now, None);

    // Assert
    assert!(effects.request_redraw);
}

#[test]
fn should_keep_confirmation_idle_when_main_adapter_has_pending_redraw() {
    // Arrange — paired adapters model main + confirmation window schedulers.
    let now = Instant::now();
    let mut main_runtime = Runtime::new();
    main_runtime.set_root(SizedBox::new(harbor_widget::layout::Size::new(20.0, 20.0)).unwrap());
    assert!(main_runtime.update(now).request_redraw);
    let mut main = WindowPresenter::new(800, 600, 1.0);

    let mut confirmation_runtime = Runtime::new();
    confirmation_runtime
        .set_root(SizedBox::new(harbor_widget::layout::Size::new(10.0, 10.0)).unwrap());
    assert!(confirmation_runtime.update(now).request_redraw);
    let mut confirmation = WindowPresenter::new(800, 600, 1.0);

    // Act
    assert!(
        main.invalidate_external(&mut main_runtime, ExternalInvalidation::new())
            .request_redraw
    );
    let confirmation_idle = confirmation.about_to_wait(&mut confirmation_runtime, now, None);

    // Assert — confirmation stays Wait/idle and does not inherit main's wake.
    assert!(!confirmation_idle.request_redraw);
    assert_eq!(
        confirmation_idle.control_flow,
        Some(ControlFlowEffect::Wait)
    );
    assert!(
        !main
            .invalidate_external(&mut main_runtime, ExternalInvalidation::new())
            .request_redraw
    );
}

#[test]
fn should_request_independent_edges_when_both_adapters_need_redraw() {
    // Arrange
    let now = Instant::now();
    let mut main_runtime = Runtime::new();
    main_runtime.set_root(SizedBox::new(harbor_widget::layout::Size::new(20.0, 20.0)).unwrap());
    assert!(main_runtime.update(now).request_redraw);
    let mut main = WindowPresenter::new(800, 600, 1.0);

    let mut confirmation_runtime = Runtime::new();
    confirmation_runtime
        .set_root(SizedBox::new(harbor_widget::layout::Size::new(10.0, 10.0)).unwrap());
    assert!(confirmation_runtime.update(now).request_redraw);
    let mut confirmation = WindowPresenter::new(800, 600, 1.0);

    // Act
    let main_wake = main.invalidate_external(&mut main_runtime, ExternalInvalidation::new());
    let confirmation_wake =
        confirmation.invalidate_external(&mut confirmation_runtime, ExternalInvalidation::new());

    // Assert
    assert!(main_wake.request_redraw);
    assert!(confirmation_wake.request_redraw);
}

#[test]
fn should_coalesce_host_retry_until_frame_starts_on_adapter() {
    // Arrange
    let mut presenter = WindowPresenter::new(800, 600, 1.0);

    // Act
    let first = presenter.request_frame();
    let second = presenter.request_frame();
    let mut runtime = Runtime::new();
    runtime.set_root(SizedBox::new(harbor_widget::layout::Size::new(8.0, 8.0)).unwrap());
    let _ = runtime.update(Instant::now());
    let _ = presenter.redraw_requested(&mut runtime, Instant::now());
    let after_frame = presenter.request_frame();

    // Assert
    assert!(first.request_redraw);
    assert!(!second.request_redraw);
    assert!(after_frame.request_redraw);
}

#[test]
fn should_request_recovery_frame_after_drawable_window_is_restored() {
    // Arrange — the runtime is clean while a minimized adapter receives a due deadline.
    let now = Instant::now();
    let mut runtime = Runtime::new();
    runtime.set_root(SizedBox::new(harbor_widget::layout::Size::new(8.0, 8.0)).unwrap());
    let _ = runtime.update(now);
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let _ = presenter.set_drawable(false);
    let _ = presenter.fold_effects(RuntimeEffects {
        control_flow: Some(ControlFlowEffect::WaitUntil(now - Duration::from_millis(1))),
        ..RuntimeEffects::default()
    });

    // Act — the non-drawable idle turn consumes the deadline before restoration.
    let suspended = presenter.about_to_wait(&mut runtime, now, None);
    let recovery = presenter.set_drawable(true);
    let restored = presenter.about_to_wait(&mut runtime, now, None);

    // Assert — restoration emits exactly one recovery edge; the following idle
    // turn does not duplicate the outstanding redraw request.
    assert!(!suspended.request_redraw);
    assert_eq!(suspended.control_flow, Some(ControlFlowEffect::Wait));
    assert!(recovery.request_redraw);
    assert!(!restored.request_redraw);
    assert_eq!(restored.control_flow, Some(ControlFlowEffect::Wait));
}

#[test]
fn should_not_request_another_frame_when_due_deadline_is_covered_by_redraw_edge() {
    // Arrange — a pending redraw edge already covers a runtime deadline that is due.
    let now = Instant::now();
    let mut runtime = Runtime::new();
    runtime.set_root(SizedBox::new(harbor_widget::layout::Size::new(8.0, 8.0)).unwrap());
    let _ = runtime.update(now);
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let scheduled = presenter.fold_effects(RuntimeEffects {
        request_redraw: true,
        control_flow: Some(ControlFlowEffect::WaitUntil(now - Duration::from_millis(1))),
        ..RuntimeEffects::default()
    });
    assert!(scheduled.request_redraw);

    // Act — consume the covered deadline, then consume its outstanding frame.
    let covered = presenter.about_to_wait(&mut runtime, now, None);
    let frame_start = presenter.redraw_requested(&mut runtime, now);
    let following_idle_turn = presenter.about_to_wait(&mut runtime, now, None);

    // Assert — clearing the deadline prevents it from producing a second frame.
    assert!(!covered.request_redraw);
    assert_eq!(covered.control_flow, Some(ControlFlowEffect::Wait));
    assert!(!frame_start.request_redraw);
    assert!(!following_idle_turn.request_redraw);
    assert_eq!(
        following_idle_turn.control_flow,
        Some(ControlFlowEffect::Wait)
    );
}

#[test]
fn should_wait_until_schedule_deadline_when_runtime_registers_external_schedule() {
    use harbor_widget::scene::primitive::{ExternalScheduleDemand, ExternalScheduleFn};

    // Arrange — schedule-sourced CF must survive adapter fold + about_to_wait
    let deadline = Instant::now() + Duration::from_secs(4);
    let schedule: Arc<ExternalScheduleFn> = Arc::new(move |_, _| ExternalScheduleDemand {
        redraw_now: false,
        deadline: Some(deadline),
        ..ExternalScheduleDemand::empty()
    });
    let mut runtime = Runtime::new();
    runtime.set_root(ExternalSurface::new(9).schedule_with(schedule));
    let _ = runtime.update(Instant::now());
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let now = Instant::now();

    // Act
    let idle = presenter.about_to_wait(&mut runtime, now, None);

    // Assert
    assert!(!idle.request_redraw);
    assert_eq!(
        idle.control_flow,
        Some(ControlFlowEffect::WaitUntil(deadline))
    );
    assert_ne!(idle.control_flow, Some(ControlFlowEffect::Poll));
}

#[test]
fn should_request_redraw_when_due_deadline_is_replaced_by_next_schedule_phase() {
    use harbor_widget::scene::primitive::{ExternalScheduleDemand, ExternalScheduleFn};

    // Arrange — stored blink deadline is due; update reports the *next* phase
    // boundary. Without consuming the due edge first, about_to_wait would wait
    // on the future deadline and never redraw (cursor stuck solid).
    let now = Instant::now();
    let next_phase = now + Duration::from_millis(530);
    let schedule: Arc<ExternalScheduleFn> = Arc::new(move |_, _| ExternalScheduleDemand {
        redraw_now: false,
        deadline: Some(next_phase),
        ..ExternalScheduleDemand::empty()
    });
    let mut runtime = Runtime::new();
    runtime.set_root(ExternalSurface::new(3).schedule_with(schedule));
    let _ = runtime.update(now);
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let _ = presenter.fold_effects(RuntimeEffects {
        control_flow: Some(ControlFlowEffect::WaitUntil(now - Duration::from_millis(1))),
        ..RuntimeEffects::default()
    });

    // Act
    let due = presenter.about_to_wait(&mut runtime, now, None);

    // Assert
    assert!(due.request_redraw);
    assert_eq!(
        due.control_flow,
        Some(ControlFlowEffect::WaitUntil(next_phase))
    );
}

#[test]
fn should_not_request_redraw_from_ineligible_schedule_redraw_now() {
    use harbor_widget::scene::primitive::{ExternalScheduleDemand, ExternalScheduleFn};

    let now = Instant::now();
    let schedule: Arc<ExternalScheduleFn> = Arc::new(move |_, _| ExternalScheduleDemand {
        redraw_now: true,
        ordinary_present_eligible: false,
        ..ExternalScheduleDemand::empty()
    });
    let mut runtime = Runtime::new();
    runtime.set_root(ExternalSurface::new(4).schedule_with(schedule));
    let _ = runtime.update(now);
    let mut presenter = WindowPresenter::new(800, 600, 1.0);

    let idle = presenter.about_to_wait(&mut runtime, now, None);

    assert!(!idle.request_redraw);
    assert!(idle.has_deferred_externals);
    assert!(!idle.force_present);
}

#[test]
fn presenter_notify_external_surface_clears_deferral_when_eligible_again() {
    use harbor_widget::scene::primitive::{ExternalScheduleDemand, ExternalScheduleFn};
    use std::sync::atomic::{AtomicBool, Ordering};

    let now = Instant::now();
    let eligible = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&eligible);
    let schedule: Arc<ExternalScheduleFn> = Arc::new(move |_, _| ExternalScheduleDemand {
        redraw_now: true,
        ordinary_present_eligible: flag.load(Ordering::Relaxed),
        ..ExternalScheduleDemand::empty()
    });
    let mut runtime = Runtime::new();
    runtime.set_root(ExternalSurface::new(9).schedule_with(schedule));
    let mut presenter = WindowPresenter::new(800, 600, 1.0);

    let deferred = presenter.notify_external_surface(&mut runtime, now);
    assert!(!deferred.request_redraw);
    assert!(deferred.has_deferred_externals);

    eligible.store(true, Ordering::Relaxed);
    let resumed = presenter.notify_external_surface(&mut runtime, now);
    assert!(resumed.request_redraw);
    assert!(!resumed.has_deferred_externals);
}
