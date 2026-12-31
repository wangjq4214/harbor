use super::event::{keyboard_to_uievent, modifiers_to_widget};
use super::presenter::{FrameAcquisition, classify_surface_texture, execute_presented_frame};
use super::*;
use crate::effects::ControlFlowEffect;
use crate::input::event::{
    Key as WidgetKey, KeyLocation as WidgetKeyLocation, KeyMetadata, KeyboardEvent, Modifiers,
    PointerPhase,
};
use crate::runtime::Runtime;
use crate::scene::primitive::{ExternalScheduleDemand, ExternalScheduleFn};
use crate::widgets::button::Button;
use crate::widgets::external_surface::ExternalSurface;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use winit::dpi::PhysicalPosition;
use winit::event::MouseButton;
use winit::keyboard::NamedKey;

#[test]
fn presented_frame_operations_are_ordered_and_stop_on_acquire_or_encode_error() {
    use std::cell::RefCell;

    for (failure, expected_order) in [
        (
            None,
            &[
                "acquire",
                "view",
                "encode",
                "submit",
                "pre_present_notify",
                "present",
            ][..],
        ),
        (Some("acquire"), &["acquire"][..]),
        (Some("encode"), &["acquire", "view", "encode"][..]),
    ] {
        let order = RefCell::new(Vec::new());
        let result = execute_presented_frame(
            || {
                order.borrow_mut().push("acquire");
                if failure == Some("acquire") {
                    Err("acquire")
                } else {
                    Ok("texture")
                }
            },
            |_| {
                order.borrow_mut().push("view");
                "view"
            },
            |_| {
                order.borrow_mut().push("encode");
                if failure == Some("encode") {
                    Err("encode")
                } else {
                    Ok("command")
                }
            },
            |_| order.borrow_mut().push("submit"),
            || order.borrow_mut().push("pre_present_notify"),
            |_| order.borrow_mut().push("present"),
        );
        assert_eq!(result, failure.map_or(Ok(()), Err), "{failure:?}");
        assert_eq!(order.borrow().as_slice(), expected_order, "{failure:?}");
    }
}

#[test]
fn surface_texture_statuses_share_production_classification() {
    // wgpu keeps SurfaceTexture construction private, so Success and
    // Suboptimal cannot be exercised here; the remaining statuses map
    // through the same classify_surface_texture seam as production.
    assert!(matches!(
        classify_surface_texture(wgpu::CurrentSurfaceTexture::Lost),
        FrameAcquisition::RecoveryRequired
    ));
    assert!(matches!(
        classify_surface_texture(wgpu::CurrentSurfaceTexture::Outdated),
        FrameAcquisition::RecoveryRequired
    ));
    assert!(matches!(
        classify_surface_texture(wgpu::CurrentSurfaceTexture::Timeout),
        FrameAcquisition::Skipped
    ));
    assert!(matches!(
        classify_surface_texture(wgpu::CurrentSurfaceTexture::Occluded),
        FrameAcquisition::Skipped
    ));
    assert!(matches!(
        classify_surface_texture(wgpu::CurrentSurfaceTexture::Validation),
        FrameAcquisition::Validation
    ));
}

#[test]
fn surface_state_tracks_drawable_transitions_and_recovery_budget() {
    let mut state = SurfaceState::new(800, 600, 1.0);
    assert!(state.can_acquire());
    assert!(state.update(800, 600, 2.0));
    assert!(state.configuration_dirty());
    assert!(!state.recovery_attempted());
    assert!(state.allow_recovery_retry());
    assert!(!state.allow_recovery_retry());
    state.reset_recovery_budget();
    assert!(state.allow_recovery_retry());

    state.update(0, 600, 2.0);
    assert!(!state.can_acquire());
    state.reset_recovery_budget();
    assert!(state.allow_recovery_retry());
}

#[test]
fn should_return_false_when_surface_state_update_receives_same_viewport() {
    // Arrange
    let mut state = SurfaceState::new(800, 600, 1.0);
    state.mark_configured();

    // Act
    let changed = state.update(800, 600, 1.0);

    // Assert
    assert!(!changed);
    assert!(!state.configuration_dirty());
}

#[test]
fn should_clear_configuration_dirty_when_surface_state_is_marked_configured() {
    // Arrange
    let mut state = SurfaceState::new(800, 600, 1.0);
    assert!(state.configuration_dirty());

    // Act
    state.mark_configured();

    // Assert
    assert!(!state.configuration_dirty());
}

#[test]
fn should_start_without_configuration_dirty_for_zero_sized_surface() {
    // Arrange / Act
    let state = SurfaceState::new(0, 0, 1.0);

    // Assert
    assert!(!state.configuration_dirty());
    assert!(!state.can_acquire());
}

#[test]
fn should_reset_recovery_budget_when_surface_state_viewport_changes() {
    // Arrange
    let mut state = SurfaceState::new(800, 600, 1.0);
    assert!(state.allow_recovery_retry());
    assert!(!state.allow_recovery_retry());

    // Act
    assert!(state.update(1024, 768, 1.0));

    // Assert
    assert!(state.allow_recovery_retry());
}

#[test]
fn should_update_adapter_and_runtime_viewport_when_window_is_resized() {
    // Arrange
    use crate::runtime::Runtime;
    use winit::dpi::PhysicalSize;

    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let mut adapter = WinitAdapter::new();
    let mut runtime = Runtime::new();
    let resized = WindowEvent::Resized(PhysicalSize::new(1024, 768));

    // Act
    let outcome = presenter.handle_event(&mut adapter, &mut runtime, &resized);

    // Assert
    assert!(outcome.is_handled());
    assert_eq!(presenter.viewport().physical_size, (1024, 768));
    assert_eq!(
        runtime.current_viewport().map(|vp| vp.physical_size),
        Some((1024, 768))
    );
    assert!(outcome.effects.request_redraw);
}

#[test]
fn should_combine_host_physical_size_when_scale_factor_changes() {
    // Arrange: DPI change often arrives before Resized; the host supplies
    // window.inner_size() so logical layout does not use a stale physical.
    // (WindowEvent::ScaleFactorChanged cannot be constructed outside winit,
    // so this exercises the same transition the lifecycle handler applies.)
    use crate::runtime::Runtime;

    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let mut adapter = WinitAdapter::new();
    let mut runtime = Runtime::new();
    adapter.set_scale_factor(2.0);

    // Act
    let outcome = presenter.handle_surface_transition(&mut adapter, &mut runtime, 1600, 1200, 2.0);

    // Assert
    assert!(outcome.is_handled());
    assert_eq!(presenter.viewport().physical_size, (1600, 1200));
    assert!((presenter.viewport().scale_factor - 2.0).abs() < f32::EPSILON);
    assert_eq!(
        runtime.current_viewport().map(|vp| vp.physical_size),
        Some((1600, 1200))
    );
    assert!(outcome.effects.request_redraw);
}

#[test]
fn should_not_request_redraw_when_resize_reports_same_viewport() {
    // Arrange
    use crate::runtime::Runtime;
    use winit::dpi::PhysicalSize;

    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let mut adapter = WinitAdapter::new();
    let mut runtime = Runtime::new();
    presenter.handle_event(
        &mut adapter,
        &mut runtime,
        &WindowEvent::Resized(PhysicalSize::new(800, 600)),
    );

    // Act
    let outcome = presenter.handle_event(
        &mut adapter,
        &mut runtime,
        &WindowEvent::Resized(PhysicalSize::new(800, 600)),
    );

    // Assert
    assert!(outcome.is_handled());
    assert!(!outcome.effects.request_redraw);
}

#[test]
fn should_mark_surface_non_drawable_when_resized_to_zero_extent() {
    // Arrange
    use crate::runtime::Runtime;
    use winit::dpi::PhysicalSize;

    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let mut adapter = WinitAdapter::new();
    let mut runtime = Runtime::new();

    // Act
    presenter.handle_event(
        &mut adapter,
        &mut runtime,
        &WindowEvent::Resized(PhysicalSize::new(0, 600)),
    );

    // Assert
    assert!(!presenter.viewport().is_drawable());
    assert_eq!(
        runtime.current_viewport().map(|vp| vp.physical_size),
        Some((0, 600))
    );
}

#[test]
fn should_not_request_redraw_when_resized_to_zero_extent() {
    // Arrange
    use crate::runtime::Runtime;
    use winit::dpi::PhysicalSize;

    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let mut adapter = WinitAdapter::new();
    let mut runtime = Runtime::new();

    // Act
    let outcome = presenter.handle_event(
        &mut adapter,
        &mut runtime,
        &WindowEvent::Resized(PhysicalSize::new(0, 600)),
    );

    // Assert: zero-size suspends acquisition without scheduling a frame.
    assert!(outcome.is_handled());
    assert!(!outcome.effects.request_redraw);
}

#[test]
fn should_request_redraw_when_restored_from_zero_extent() {
    // Arrange
    use crate::runtime::Runtime;
    use winit::dpi::PhysicalSize;

    let mut presenter = WindowPresenter::new(0, 0, 1.0);
    let mut adapter = WinitAdapter::new();
    let mut runtime = Runtime::new();
    presenter.handle_event(
        &mut adapter,
        &mut runtime,
        &WindowEvent::Resized(PhysicalSize::new(0, 0)),
    );

    // Act
    let outcome = presenter.handle_event(
        &mut adapter,
        &mut runtime,
        &WindowEvent::Resized(PhysicalSize::new(800, 600)),
    );

    // Assert
    assert!(outcome.is_handled());
    assert!(presenter.viewport().is_drawable());
    assert!(outcome.effects.request_redraw);
}

#[test]
fn should_suspend_acquisition_while_occluded_and_resume_on_uncover() {
    use crate::runtime::Runtime;

    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let mut adapter = WinitAdapter::new();
    let mut runtime = Runtime::new();

    let hidden = presenter.handle_event(&mut adapter, &mut runtime, &WindowEvent::Occluded(true));
    assert!(hidden.is_handled());
    assert!(!presenter.can_acquire());
    assert!(!hidden.effects.request_redraw);

    let shown = presenter.handle_event(&mut adapter, &mut runtime, &WindowEvent::Occluded(false));
    assert!(shown.is_handled());
    assert!(presenter.can_acquire());
    assert!(shown.effects.request_redraw);
}

#[test]
fn should_turn_validation_acquisition_into_fatal_outcome() {
    let mut presenter = WindowPresenter::new(800, 600, 1.0);

    let outcome = presenter.finish_acquisition(
        RuntimeEffects::default(),
        FrameAcquisition::<&str>::Validation,
        |_| Ok(()),
    );

    assert!(outcome.is_fatal());
    assert!(matches!(
        outcome.fatal_error(),
        Some(FrameError::Validation(message)) if message.contains("validation")
    ));
    assert!(!outcome.effects().request_redraw);
}

#[test]
fn should_request_one_recovery_frame_when_acquisition_is_lost() {
    // Arrange
    use crate::runtime::Runtime;

    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let mut runtime = Runtime::new();
    let frame_start = RuntimeEffects::default();

    // Act
    let first = presenter.finish_acquisition(
        frame_start.clone(),
        FrameAcquisition::<&str>::RecoveryRequired,
        |_| Ok(()),
    );
    // Host consumes the recovery redraw before the next acquisition attempt.
    let _ = presenter.redraw_requested(&mut runtime, Instant::now());
    let second = presenter.finish_acquisition(
        frame_start,
        FrameAcquisition::<&str>::RecoveryRequired,
        |_| Ok(()),
    );

    // Assert: one internal retry, then surface recovery becomes fatal
    // instead of silently stalling the window.
    assert!(first.is_recovery_required());
    assert!(first.effects().request_redraw);
    assert!(second.is_fatal());
    assert!(!second.effects().request_redraw);
}

#[test]
fn should_reset_recovery_budget_when_external_invalidation_arrives() {
    // Arrange
    use crate::effects::ExternalInvalidation;
    use crate::runtime::Runtime;

    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let mut runtime = Runtime::new();
    let exhausted = presenter.finish_acquisition(
        RuntimeEffects::default(),
        FrameAcquisition::<&str>::RecoveryRequired,
        |_| Ok(()),
    );
    assert!(exhausted.effects().request_redraw);
    let _ = presenter.redraw_requested(&mut runtime, Instant::now());
    let blocked = presenter.finish_acquisition(
        RuntimeEffects::default(),
        FrameAcquisition::<&str>::RecoveryRequired,
        |_| Ok(()),
    );
    assert!(blocked.is_fatal());
    assert!(!blocked.effects().request_redraw);

    // Act: a fresh external wake restores the one-retry budget.
    let _ = presenter.invalidate_external(&mut runtime, ExternalInvalidation::new());
    let _ = presenter.redraw_requested(&mut runtime, Instant::now());
    let retry = presenter.finish_acquisition(
        RuntimeEffects::default(),
        FrameAcquisition::<&str>::RecoveryRequired,
        |_| Ok(()),
    );

    // Assert
    assert!(retry.is_recovery_required());
    assert!(retry.effects().request_redraw);
}

#[test]
fn should_not_request_recovery_frame_when_acquisition_is_skipped() {
    // Arrange
    let mut presenter = WindowPresenter::new(800, 600, 1.0);

    // Act
    let outcome = presenter.finish_acquisition(
        RuntimeEffects::default(),
        FrameAcquisition::<&str>::Skipped,
        |_| Ok(()),
    );

    // Assert: timeout/occluded/validation skip without completion or retry.
    assert!(!outcome.is_presented());
    assert!(!outcome.is_recovery_required());
    assert!(!outcome.effects().request_redraw);
}

#[test]
fn should_request_recovery_frame_when_presentation_is_suboptimal() {
    // Arrange
    use crate::runtime::Runtime;

    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let mut runtime = Runtime::new();

    // Act
    let first = presenter.finish_acquisition(
        RuntimeEffects::default(),
        FrameAcquisition::Suboptimal("ok"),
        |_| Ok(()),
    );
    let _ = presenter.redraw_requested(&mut runtime, Instant::now());
    let second = presenter.finish_acquisition(
        RuntimeEffects::default(),
        FrameAcquisition::Suboptimal("ok"),
        |_| Ok(()),
    );

    // Assert
    assert!(first.is_presented());
    assert!(first.is_suboptimal());
    assert!(first.effects().request_redraw);
    assert!(second.is_presented());
    assert!(second.is_suboptimal());
    assert!(!second.effects().request_redraw);
}

#[test]
fn should_restore_recovery_budget_after_successful_presentation() {
    // Arrange
    use crate::runtime::Runtime;

    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let mut runtime = Runtime::new();
    let exhausted = presenter.finish_acquisition(
        RuntimeEffects::default(),
        FrameAcquisition::<&str>::RecoveryRequired,
        |_| Ok(()),
    );
    assert!(exhausted.effects().request_redraw);
    let _ = presenter.redraw_requested(&mut runtime, Instant::now());

    // Act: a successful present resets the one-retry budget.
    let presented = presenter.finish_acquisition(
        RuntimeEffects::default(),
        FrameAcquisition::Presented("ok"),
        |_| Ok(()),
    );
    let retry = presenter.finish_acquisition(
        RuntimeEffects::default(),
        FrameAcquisition::<&str>::RecoveryRequired,
        |_| Ok(()),
    );

    // Assert
    assert!(presented.is_presented());
    assert!(retry.is_recovery_required());
    assert!(retry.effects().request_redraw);
}

#[test]
fn acquisition_policy_returns_frame_start_effects_and_completes_only_presented_frames() {
    use crate::effects::{ControlFlowEffect, CursorEffect, CursorShape};
    use std::cell::Cell;

    let frame_start = RuntimeEffects {
        request_redraw: true,
        control_flow: Some(ControlFlowEffect::wait_until(Instant::now())),
        cursor: Some(CursorEffect::set_cursor(CursorShape::Pointer)),
        ..RuntimeEffects::default()
    };

    // A skipped acquisition returns exactly the frame-start batch and does
    // not invoke presentation or consume the active continuation.
    {
        let mut presenter = WindowPresenter::new(800, 600, 1.0);
        presenter.fold_effects(RuntimeEffects {
            control_flow: Some(ControlFlowEffect::poll()),
            ..RuntimeEffects::default()
        });
        let present_count = Cell::new(0);
        let outcome = presenter.finish_acquisition(
            frame_start.clone(),
            FrameAcquisition::<&str>::Skipped,
            |_| {
                present_count.set(present_count.get() + 1);
                Ok(())
            },
        );

        assert_eq!(outcome.effects(), &frame_start);
        assert!(!outcome.is_presented());
        assert_eq!(present_count.get(), 0);

        let continuation = presenter.frame_completed(Instant::now());
        assert!(continuation.request_redraw);
        assert_eq!(continuation.control_flow, Some(ControlFlowEffect::Poll));
    }

    // RecoveryRequired grants one retry edge; that pending redraw means the
    // scheduler has already consumed the continuation opportunity.
    {
        let mut presenter = WindowPresenter::new(800, 600, 1.0);
        presenter.fold_effects(RuntimeEffects {
            control_flow: Some(ControlFlowEffect::poll()),
            ..RuntimeEffects::default()
        });
        let present_count = Cell::new(0);
        let outcome = presenter.finish_acquisition(
            RuntimeEffects::default(),
            FrameAcquisition::<&str>::RecoveryRequired,
            |_| {
                present_count.set(present_count.get() + 1);
                Ok(())
            },
        );

        assert!(outcome.is_recovery_required());
        assert!(outcome.effects().request_redraw);
        assert_eq!(present_count.get(), 0);
        assert!(!presenter.frame_completed(Instant::now()).request_redraw);
    }

    for (acquisition, expected_suboptimal) in [
        (FrameAcquisition::Presented("success"), false),
        (FrameAcquisition::Suboptimal("suboptimal"), true),
    ] {
        let mut presenter = WindowPresenter::new(800, 600, 1.0);
        presenter.fold_effects(RuntimeEffects {
            control_flow: Some(ControlFlowEffect::poll()),
            ..RuntimeEffects::default()
        });
        let present_count = Cell::new(0);
        let outcome = presenter.finish_acquisition(frame_start.clone(), acquisition, |label| {
            assert_eq!(
                label,
                if expected_suboptimal {
                    "suboptimal"
                } else {
                    "success"
                }
            );
            present_count.set(present_count.get() + 1);
            Ok(())
        });

        assert!(outcome.is_presented());
        assert_eq!(outcome.is_suboptimal(), expected_suboptimal);
        assert_eq!(present_count.get(), 1);
        assert!(outcome.effects().request_redraw);
        assert_eq!(
            outcome.effects().control_flow,
            Some(ControlFlowEffect::Poll)
        );
        assert_eq!(outcome.effects().cursor, frame_start.cursor);
    }

    // An execution failure is not a completed presentation, so it keeps
    // only frame-start effects and leaves completion available to the host.
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    presenter.fold_effects(RuntimeEffects {
        control_flow: Some(ControlFlowEffect::poll()),
        ..RuntimeEffects::default()
    });
    let failed = presenter.finish_acquisition(
        frame_start.clone(),
        FrameAcquisition::Presented("failed"),
        |_| Err(FrameError::other("encode")),
    );
    assert!(failed.is_fatal());
    assert_eq!(failed.effects(), &frame_start);
    assert!(presenter.frame_completed(Instant::now()).request_redraw);
}

#[test]
fn outcomes_distinguish_supported_noop_and_unsupported_events() {
    let handled = WinitEventOutcome::handled(RuntimeEffects::default());
    assert!(handled.handled);
    assert!(handled.is_handled());
    assert!(handled.effects.is_noop());

    let unhandled = WinitEventOutcome::unhandled();
    assert!(!unhandled.handled);
    assert!(!unhandled.is_handled());
    assert!(unhandled.effects.is_noop());
}

#[test]
fn state_only_events_are_handled_without_dispatch() {
    let mut adapter = WinitAdapter::new();
    let mut runtime = Runtime::new();
    let outcome = adapter.handle_event(
        &mut runtime,
        &WindowEvent::Ime(Ime::Preedit("draft".into(), Some((0, 5)))),
    );
    assert!(outcome.handled);
    assert!(outcome.effects.is_noop());
    assert!(adapter.ime_composing);
}

#[test]
fn ime_commit_is_the_only_composition_text_event() {
    let mut adapter = WinitAdapter::new();
    let mut runtime = Runtime::new();
    adapter.handle_event(&mut runtime, &WindowEvent::Ime(Ime::Enabled));
    // When IME is enabled but not composing (no preedit), normal characters are forwarded.
    assert!(
        keyboard_to_uievent(
            &Key::Character("a".into()),
            ElementState::Pressed,
            KeyLocation::Standard,
            ModifiersState::empty(),
            false,
        )
        .is_some()
    );

    // When preedit is active (composing), direct character KeyDown is suppressed.
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::Ime(Ime::Preedit("ni".into(), Some((0, 2)))),
    );
    assert!(
        keyboard_to_uievent(
            &Key::Character("a".into()),
            ElementState::Pressed,
            KeyLocation::Standard,
            ModifiersState::empty(),
            adapter.ime_composing,
        )
        .is_none()
    );

    let outcome = adapter.handle_event(&mut runtime, &WindowEvent::Ime(Ime::Commit("你".into())));
    assert!(outcome.handled);
    assert!(!adapter.ime_composing);
}

#[test]
fn ime_keeps_shortcuts_navigation_and_numpad_keys_active() {
    let modifiers = ModifiersState::empty();
    assert!(
        keyboard_to_uievent(
            &Key::Named(NamedKey::ArrowUp),
            ElementState::Pressed,
            KeyLocation::Standard,
            modifiers,
            true,
        )
        .is_some()
    );
    assert!(
        keyboard_to_uievent(
            &Key::Character("1".into()),
            ElementState::Pressed,
            KeyLocation::Numpad,
            modifiers,
            true,
        )
        .is_some()
    );
    assert!(
        keyboard_to_uievent(
            &Key::Character("c".into()),
            ElementState::Pressed,
            KeyLocation::Standard,
            ModifiersState::CONTROL,
            true,
        )
        .is_some()
    );
}

#[test]
fn ime_enable_clears_preedit_without_suppressing_direct_keys() {
    let mut adapter = WinitAdapter::new();
    let mut runtime = Runtime::new();
    adapter.handle_event(&mut runtime, &WindowEvent::Ime(Ime::Enabled));

    // Direct ASCII character press (e.g. typing in cmd.exe) without preedit
    let key_a = keyboard_to_uievent(
        &Key::Character("a".into()),
        ElementState::Pressed,
        KeyLocation::Standard,
        ModifiersState::empty(),
        adapter.ime_composing,
    );
    assert!(
        key_a.is_some(),
        "Character 'a' should not be suppressed when not composing"
    );

    // Enter key press without preedit
    let key_enter = keyboard_to_uievent(
        &Key::Named(NamedKey::Enter),
        ElementState::Pressed,
        KeyLocation::Standard,
        ModifiersState::empty(),
        adapter.ime_composing,
    );
    assert!(key_enter.is_some(), "Enter should never be suppressed");

    // Ctrl+C press
    let key_ctrl_c = keyboard_to_uievent(
        &Key::Character("c".into()),
        ElementState::Pressed,
        KeyLocation::Standard,
        ModifiersState::CONTROL,
        adapter.ime_composing,
    );
    assert!(key_ctrl_c.is_some(), "Ctrl+C should never be suppressed");
}

#[test]
fn empty_preedit_clears_composing_state_and_restores_character_keydown() {
    let mut adapter = WinitAdapter::new();
    let mut runtime = Runtime::new();
    adapter.handle_event(&mut runtime, &WindowEvent::Ime(Ime::Enabled));

    // Preedit with text sets composing state
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::Ime(Ime::Preedit("draft".into(), Some((0, 5)))),
    );
    assert!(adapter.ime_composing);

    // Winit clearing marked text with empty preedit clears composing state
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::Ime(Ime::Preedit(String::new(), None)),
    );
    assert!(!adapter.ime_composing);

    // Direct character KeyDown is restored
    let key_a = keyboard_to_uievent(
        &Key::Character("a".into()),
        ElementState::Pressed,
        KeyLocation::Standard,
        ModifiersState::empty(),
        adapter.ime_composing,
    );
    assert!(
        key_a.is_some(),
        "Character should not be suppressed after empty preedit clears composition"
    );
}

#[test]
fn keyboard_conversion_preserves_press_release_named_and_numpad_keys() {
    let down = keyboard_to_uievent(
        &Key::Named(NamedKey::F5),
        ElementState::Pressed,
        KeyLocation::Standard,
        ModifiersState::SHIFT,
        false,
    );
    assert_eq!(
        down,
        Some(UiEvent::Keyboard(KeyboardEvent::key_down(
            WidgetKey::F5,
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        )))
    );

    let up = keyboard_to_uievent(
        &Key::Named(NamedKey::Enter),
        ElementState::Released,
        KeyLocation::Numpad,
        ModifiersState::empty(),
        false,
    );
    assert_eq!(
        up,
        Some(UiEvent::Keyboard(KeyboardEvent::KeyUp {
            key: WidgetKey::NumpadEnter,
            modifiers: Modifiers::default(),
            metadata: KeyMetadata {
                location: WidgetKeyLocation::Numpad,
                ..KeyMetadata::default()
            },
        }))
    );
}

fn modifier_combinations() -> [ModifiersState; 6] {
    [
        ModifiersState::empty(),
        ModifiersState::SHIFT,
        ModifiersState::CONTROL,
        ModifiersState::ALT,
        ModifiersState::SUPER,
        ModifiersState::SHIFT
            | ModifiersState::CONTROL
            | ModifiersState::ALT
            | ModifiersState::SUPER,
    ]
}
#[test]
fn supported_named_keys_and_modifier_bits_are_preserved() {
    let supported = [
        (NamedKey::Tab, WidgetKey::Tab),
        (NamedKey::Enter, WidgetKey::Enter),
        (NamedKey::Space, WidgetKey::Space),
        (NamedKey::Escape, WidgetKey::Escape),
        (NamedKey::Backspace, WidgetKey::Backspace),
        (NamedKey::Insert, WidgetKey::Insert),
        (NamedKey::Delete, WidgetKey::Delete),
        (NamedKey::F1, WidgetKey::F1),
        (NamedKey::F2, WidgetKey::F2),
        (NamedKey::F3, WidgetKey::F3),
        (NamedKey::F4, WidgetKey::F4),
        (NamedKey::F5, WidgetKey::F5),
        (NamedKey::F6, WidgetKey::F6),
        (NamedKey::F7, WidgetKey::F7),
        (NamedKey::F8, WidgetKey::F8),
        (NamedKey::F9, WidgetKey::F9),
        (NamedKey::F10, WidgetKey::F10),
        (NamedKey::F11, WidgetKey::F11),
        (NamedKey::F12, WidgetKey::F12),
        (NamedKey::ArrowUp, WidgetKey::ArrowUp),
        (NamedKey::ArrowDown, WidgetKey::ArrowDown),
        (NamedKey::ArrowLeft, WidgetKey::ArrowLeft),
        (NamedKey::ArrowRight, WidgetKey::ArrowRight),
        (NamedKey::Home, WidgetKey::Home),
        (NamedKey::End, WidgetKey::End),
        (NamedKey::PageUp, WidgetKey::PageUp),
        (NamedKey::PageDown, WidgetKey::PageDown),
    ];
    for (named, expected_key) in supported {
        for modifiers in modifier_combinations() {
            let event = keyboard_to_uievent(
                &Key::Named(named),
                ElementState::Pressed,
                KeyLocation::Standard,
                modifiers,
                false,
            );
            assert_eq!(
                event,
                Some(UiEvent::Keyboard(KeyboardEvent::key_down(
                    expected_key,
                    modifiers_to_widget(modifiers),
                )))
            );
        }
    }
}

#[test]
fn character_and_numpad_matrix_preserves_modifier_combinations() {
    for modifiers in modifier_combinations() {
        for (text, expected) in [
            ("a", WidgetKey::Character('a')),
            ("é", WidgetKey::Character('é')),
        ] {
            assert_eq!(
                keyboard_to_uievent(
                    &Key::Character(text.into()),
                    ElementState::Pressed,
                    KeyLocation::Standard,
                    modifiers,
                    false,
                ),
                Some(UiEvent::Keyboard(KeyboardEvent::key_down(
                    expected,
                    modifiers_to_widget(modifiers),
                )))
            );
            assert_eq!(
                keyboard_to_uievent(
                    &Key::Character(text.into()),
                    ElementState::Pressed,
                    KeyLocation::Numpad,
                    modifiers,
                    false,
                ),
                Some(UiEvent::Keyboard(KeyboardEvent::KeyDown {
                    key: match expected {
                        WidgetKey::Character(ch) => WidgetKey::NumpadCharacter(ch),
                        _ => unreachable!(),
                    },
                    modifiers: modifiers_to_widget(modifiers),
                    metadata: KeyMetadata {
                        location: WidgetKeyLocation::Numpad,
                        ..KeyMetadata::default()
                    },
                }))
            );
        }
        assert_eq!(
            keyboard_to_uievent(
                &Key::Named(NamedKey::Enter),
                ElementState::Released,
                KeyLocation::Numpad,
                modifiers,
                false,
            ),
            Some(UiEvent::Keyboard(KeyboardEvent::KeyUp {
                key: WidgetKey::NumpadEnter,
                modifiers: modifiers_to_widget(modifiers),
                metadata: KeyMetadata {
                    location: WidgetKeyLocation::Numpad,
                    ..KeyMetadata::default()
                },
            }))
        );
    }
}

#[test]
fn mouse_button_mapping_covers_supported_and_unsupported_variants() {
    assert_eq!(
        mouse_button(MouseButton::Left),
        Some((0, PointerButton::Left))
    );
    assert_eq!(
        mouse_button(MouseButton::Right),
        Some((1, PointerButton::Right))
    );
    assert_eq!(
        mouse_button(MouseButton::Middle),
        Some((2, PointerButton::Middle))
    );
    assert_eq!(mouse_button(MouseButton::Other(8)), None);
}

#[test]
fn pointer_positions_are_physical_until_dispatch_and_scale_changes_apply() {
    let mut adapter = WinitAdapter::new();
    adapter.set_scale_factor(2.0);
    let event = WindowEvent::CursorMoved {
        device_id: winit::event::DeviceId::dummy(),
        position: PhysicalPosition::new(80.0, 40.0),
    };
    let converted = adapter.convert_event(&event).unwrap();
    assert_eq!(
        converted,
        UiEvent::Pointer(PointerEvent::new(
            Point::new(40.0, 20.0),
            PointerPhase::Move,
            PointerButton::Left,
            0,
        ))
    );

    let click = WindowEvent::MouseInput {
        device_id: winit::event::DeviceId::dummy(),
        state: ElementState::Pressed,
        button: MouseButton::Left,
    };
    assert_eq!(
        adapter.convert_event(&click).unwrap(),
        UiEvent::Pointer(PointerEvent::new(
            Point::new(40.0, 20.0),
            PointerPhase::Down,
            PointerButton::Left,
            0,
        ))
    );
}

#[test]
fn wheel_conversion_preserves_line_and_pixel_payloads() {
    let mut adapter = WinitAdapter::new();
    adapter.mouse_position = Point::new(12.0, 18.0);

    let line = adapter
        .convert_event(&WindowEvent::MouseWheel {
            device_id: winit::event::DeviceId::dummy(),
            delta: MouseScrollDelta::LineDelta(1.5, -2.0),
            phase: winit::event::TouchPhase::Moved,
        })
        .unwrap();
    assert_eq!(
        line,
        UiEvent::Pointer(PointerEvent::new(
            Point::new(12.0, 18.0),
            PointerPhase::WheelLine { dx: 1.5, dy: -2.0 },
            PointerButton::Left,
            0,
        ))
    );

    adapter.set_scale_factor(2.0);
    let pixel = adapter
        .convert_event(&WindowEvent::MouseWheel {
            device_id: winit::event::DeviceId::dummy(),
            delta: MouseScrollDelta::PixelDelta(PhysicalPosition::new(3.0, 4.0)),
            phase: winit::event::TouchPhase::Moved,
        })
        .unwrap();
    assert_eq!(
        pixel,
        UiEvent::Pointer(PointerEvent::new(
            Point::new(6.0, 9.0),
            PointerPhase::WheelPixel { dx: 1.5, dy: 2.0 },
            PointerButton::Left,
            0,
        ))
    );
}

#[test]
fn touch_conversion_preserves_all_phases_ids_and_scale() {
    let mut adapter = WinitAdapter::new();
    adapter.set_scale_factor(2.0);
    for (source, expected) in [
        (TouchPhase::Started, PointerPhase::Down),
        (TouchPhase::Moved, PointerPhase::Move),
        (TouchPhase::Ended, PointerPhase::Up),
    ] {
        let event = WindowEvent::Touch(winit::event::Touch {
            device_id: winit::event::DeviceId::dummy(),
            phase: source,
            location: PhysicalPosition::new(20.0, 10.0),
            force: None,
            id: 9,
        });
        assert_eq!(
            adapter.convert_event(&event),
            Some(UiEvent::Pointer(PointerEvent::new(
                Point::new(10.0, 5.0),
                expected,
                PointerButton::Left,
                TOUCH_POINTER_ID_BASE | 1,
            )))
        );
    }
    // A terminal phase releases the contact identity; a later malformed
    // event for the same source is treated as a new namespaced contact.
    let cancelled = WindowEvent::Touch(winit::event::Touch {
        device_id: winit::event::DeviceId::dummy(),
        phase: TouchPhase::Cancelled,
        location: PhysicalPosition::new(20.0, 10.0),
        force: None,
        id: 9,
    });
    assert_eq!(
        adapter.convert_event(&cancelled),
        Some(UiEvent::Pointer(PointerEvent::new(
            Point::new(10.0, 5.0),
            PointerPhase::Cancel,
            PointerButton::Left,
            TOUCH_POINTER_ID_BASE | 2,
        )))
    );
}

#[test]
fn touch_contacts_are_namespaced_and_do_not_contaminate_mouse_position() {
    let mut adapter = WinitAdapter::new();
    adapter.set_scale_factor(2.0);

    let mouse_move = WindowEvent::CursorMoved {
        device_id: winit::event::DeviceId::dummy(),
        position: PhysicalPosition::new(80.0, 40.0),
    };
    let touch_zero = WindowEvent::Touch(winit::event::Touch {
        device_id: winit::event::DeviceId::dummy(),
        phase: TouchPhase::Started,
        location: PhysicalPosition::new(20.0, 10.0),
        force: None,
        id: 0,
    });
    let touch_one = WindowEvent::Touch(winit::event::Touch {
        device_id: winit::event::DeviceId::dummy(),
        phase: TouchPhase::Started,
        location: PhysicalPosition::new(40.0, 20.0),
        force: None,
        id: 1,
    });
    let mouse_down = WindowEvent::MouseInput {
        device_id: winit::event::DeviceId::dummy(),
        state: ElementState::Pressed,
        button: MouseButton::Left,
    };

    let mouse = adapter.convert_event(&mouse_move).unwrap();
    let first_touch = adapter.convert_event(&touch_zero).unwrap();
    let second_touch = adapter.convert_event(&touch_one).unwrap();
    let mouse_after_touch = adapter.convert_event(&mouse_down).unwrap();

    let mouse_id = mouse.pointer_id().unwrap();
    let first_id = first_touch.pointer_id().unwrap();
    let second_id = second_touch.pointer_id().unwrap();
    assert_eq!(mouse_id, 0);
    assert_eq!(first_id, TOUCH_POINTER_ID_BASE | 1);
    assert_eq!(second_id, TOUCH_POINTER_ID_BASE | 2);
    assert_ne!(first_id, second_id);
    assert_ne!(mouse_id, first_id);
    assert_eq!(
        mouse_after_touch,
        UiEvent::Pointer(PointerEvent::new(
            Point::new(40.0, 20.0),
            PointerPhase::Down,
            PointerButton::Left,
            0,
        ))
    );

    // A later move for one touch contact changes only that contact's
    // position; the physical mouse position remains the click position.
    let touch_move = WindowEvent::Touch(winit::event::Touch {
        device_id: winit::event::DeviceId::dummy(),
        phase: TouchPhase::Moved,
        location: PhysicalPosition::new(60.0, 30.0),
        force: None,
        id: 0,
    });
    adapter.convert_event(&touch_move);
    assert_eq!(
        adapter.convert_event(&mouse_down).unwrap().pointer_id(),
        Some(0)
    );
    assert_eq!(
        adapter.convert_event(&mouse_down).unwrap(),
        UiEvent::Pointer(PointerEvent::new(
            Point::new(40.0, 20.0),
            PointerPhase::Down,
            PointerButton::Left,
            0,
        ))
    );
}

#[test]
fn scale_changes_after_cursor_move_are_applied_to_later_mouse_input() {
    let mut adapter = WinitAdapter::new();
    let cursor = WindowEvent::CursorMoved {
        device_id: winit::event::DeviceId::dummy(),
        position: PhysicalPosition::new(80.0, 40.0),
    };
    adapter.convert_event(&cursor);
    adapter.set_scale_factor(2.0);

    let wheel = WindowEvent::MouseWheel {
        device_id: winit::event::DeviceId::dummy(),
        delta: MouseScrollDelta::LineDelta(1.0, 2.0),
        phase: TouchPhase::Moved,
    };
    assert_eq!(
        adapter.convert_event(&wheel).unwrap(),
        UiEvent::Pointer(PointerEvent::new(
            Point::new(40.0, 20.0),
            PointerPhase::WheelLine { dx: 1.0, dy: 2.0 },
            PointerButton::Left,
            0,
        ))
    );
}

#[test]
fn adapter_dispatches_focus_events_and_forwards_redraw_effects() {
    let mut runtime = Runtime::new();
    runtime.set_root(crate::widgets::button::Button::text("OK"));
    runtime.update(Instant::now());
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        crate::input::event::Key::Tab,
        Default::default(),
    )));
    assert!(runtime.input().focus_visible());

    let mut adapter = WinitAdapter::new();
    let lost = adapter.handle_event(&mut runtime, &WindowEvent::Focused(false));
    assert!(lost.handled);
    assert!(lost.effects.request_redraw);
    let _ = runtime.update(Instant::now());

    let gained = adapter.handle_event(&mut runtime, &WindowEvent::Focused(true));
    assert!(gained.handled);
    assert!(gained.effects.request_redraw);
}

#[test]
fn unsupported_events_are_unhandled() {
    let mut adapter = WinitAdapter::new();
    let mut runtime = Runtime::new();
    let outcome = adapter.handle_event(&mut runtime, &WindowEvent::RedrawRequested);
    assert!(!outcome.handled);
    assert!(outcome.effects.is_noop());
}

#[test]
fn focus_loss_clears_window_transient_state() {
    let mut adapter = WinitAdapter::new();
    adapter.modifiers = ModifiersState::SHIFT;
    adapter.ime_composing = true;
    let mut runtime = Runtime::new();
    let outcome = adapter.handle_event(&mut runtime, &WindowEvent::Focused(false));
    assert!(outcome.handled);
    assert_eq!(adapter.modifiers, ModifiersState::empty());
    assert!(!adapter.ime_composing);

    adapter.handle_event(&mut runtime, &WindowEvent::Focused(true));
    assert!(
        keyboard_to_uievent(
            &Key::Character("x".into()),
            ElementState::Pressed,
            KeyLocation::Standard,
            adapter.modifiers,
            adapter.ime_composing,
        )
        .is_some()
    );
}

#[test]
fn blocked_widget_events_preserve_native_state_without_cross_generation_release() {
    let mut adapter = WinitAdapter::new();
    adapter.observe_blocked_widget_event(&WindowEvent::ModifiersChanged(
        ModifiersState::CONTROL.into(),
    ));
    adapter.observe_blocked_widget_event(&WindowEvent::Ime(Ime::Preedit(
        "draft".into(),
        Some((0, 5)),
    )));
    adapter.observe_blocked_widget_event(&WindowEvent::CursorMoved {
        device_id: winit::event::DeviceId::dummy(),
        position: PhysicalPosition::new(20.0, 30.0),
    });
    adapter.observe_blocked_widget_event(&WindowEvent::MouseInput {
        device_id: winit::event::DeviceId::dummy(),
        state: ElementState::Pressed,
        button: MouseButton::Left,
    });

    assert_eq!(adapter.modifiers, ModifiersState::CONTROL);
    assert!(adapter.ime_composing);
    assert_eq!(adapter.mouse_position, Point::new(20.0, 30.0));
    assert!(adapter.quarantine_pointer_event(&WindowEvent::MouseInput {
        device_id: winit::event::DeviceId::dummy(),
        state: ElementState::Released,
        button: MouseButton::Left,
    }));

    adapter.observe_blocked_widget_event(&WindowEvent::Ime(Ime::Preedit(String::new(), None)));
    assert!(!adapter.ime_composing);
}

#[test]
fn adapters_keep_pointer_state_isolated() {
    let mut first = WinitAdapter::new();
    let second = WinitAdapter::new();
    first.set_scale_factor(2.0);
    first.mouse_position = Point::new(10.0, 20.0);
    assert_eq!(second.scale_factor, 1.0);
    assert_eq!(second.mouse_position, Point::ZERO);
}

#[test]
fn adapter_dispatches_pointer_input_directly_to_button() {
    let clicked = Arc::new(AtomicBool::new(false));
    let clicked_clone = Arc::clone(&clicked);
    let mut runtime = Runtime::new();
    runtime.set_root(Button::text("OK").on_click(move |_| {
        clicked_clone.store(true, Ordering::SeqCst);
    }));
    runtime.update(Instant::now());
    let mut adapter = WinitAdapter::new();

    adapter.handle_event(
        &mut runtime,
        &WindowEvent::CursorMoved {
            device_id: winit::event::DeviceId::dummy(),
            position: PhysicalPosition::new(4.0, 4.0),
        },
    );
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::MouseInput {
            device_id: winit::event::DeviceId::dummy(),
            state: ElementState::Pressed,
            button: MouseButton::Left,
        },
    );
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::MouseInput {
            device_id: winit::event::DeviceId::dummy(),
            state: ElementState::Released,
            button: MouseButton::Left,
        },
    );

    assert!(clicked.load(Ordering::SeqCst));
}

#[test]
fn focus_loss_cancels_button_capture_before_later_mouse_up() {
    let clicked = Arc::new(AtomicBool::new(false));
    let clicked_clone = Arc::clone(&clicked);
    let mut runtime = Runtime::new();
    runtime.set_root(Button::text("OK").on_click(move |_| {
        clicked_clone.store(true, Ordering::SeqCst);
    }));
    runtime.update(Instant::now());
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let mut adapter = WinitAdapter::new();

    let hover = presenter.handle_event(
        &mut adapter,
        &mut runtime,
        &WindowEvent::CursorMoved {
            device_id: winit::event::DeviceId::dummy(),
            position: PhysicalPosition::new(4.0, 4.0),
        },
    );
    assert!(hover.effects.request_redraw);
    presenter.handle_event(
        &mut adapter,
        &mut runtime,
        &WindowEvent::MouseInput {
            device_id: winit::event::DeviceId::dummy(),
            state: ElementState::Pressed,
            button: MouseButton::Left,
        },
    );
    let focus_loss =
        presenter.handle_event(&mut adapter, &mut runtime, &WindowEvent::Focused(false));
    // Hover already owns the outstanding redraw edge; later cancel work coalesces.
    assert!(!focus_loss.effects.request_redraw);
    assert!(runtime.input().captor(0).is_none());

    presenter.handle_event(
        &mut adapter,
        &mut runtime,
        &WindowEvent::CursorMoved {
            device_id: winit::event::DeviceId::dummy(),
            position: PhysicalPosition::new(500.0, 500.0),
        },
    );
    presenter.handle_event(
        &mut adapter,
        &mut runtime,
        &WindowEvent::MouseInput {
            device_id: winit::event::DeviceId::dummy(),
            state: ElementState::Released,
            button: MouseButton::Left,
        },
    );
    assert!(!clicked.load(Ordering::SeqCst));
}

#[test]
fn pointer_leave_preserves_button_capture_while_surface_suspend_cancels_it() {
    fn press(runtime: &mut Runtime, adapter: &mut WinitAdapter) {
        adapter.handle_event(
            runtime,
            &WindowEvent::CursorMoved {
                device_id: winit::event::DeviceId::dummy(),
                position: PhysicalPosition::new(4.0, 4.0),
            },
        );
        adapter.handle_event(
            runtime,
            &WindowEvent::MouseInput {
                device_id: winit::event::DeviceId::dummy(),
                state: ElementState::Pressed,
                button: MouseButton::Left,
            },
        );
        assert!(runtime.input().captor(0).is_some());
    }

    let clicked = Arc::new(AtomicBool::new(false));
    let clicked_clone = Arc::clone(&clicked);
    let mut runtime = Runtime::new();
    runtime.set_root(Button::text("OK").on_click(move |_| {
        clicked_clone.store(true, Ordering::SeqCst);
    }));
    runtime.update(Instant::now());
    let mut adapter = WinitAdapter::with_scale(1.0);
    press(&mut runtime, &mut adapter);
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::CursorLeft {
            device_id: winit::event::DeviceId::dummy(),
        },
    );
    assert!(runtime.input().hovered().is_none());
    assert!(runtime.input().captor(0).is_some());

    // Releasing outside the button ends capture without activating it.
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::CursorMoved {
            device_id: winit::event::DeviceId::dummy(),
            position: PhysicalPosition::new(500.0, 500.0),
        },
    );
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::MouseInput {
            device_id: winit::event::DeviceId::dummy(),
            state: ElementState::Released,
            button: MouseButton::Left,
        },
    );
    assert!(runtime.input().captor(0).is_none());
    assert!(!clicked.load(Ordering::SeqCst));

    adapter.handle_event(
        &mut runtime,
        &WindowEvent::CursorEntered {
            device_id: winit::event::DeviceId::dummy(),
        },
    );
    press(&mut runtime, &mut adapter);
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    presenter.handle_event(
        &mut adapter,
        &mut runtime,
        &WindowEvent::Resized(winit::dpi::PhysicalSize::new(0, 0)),
    );
    assert!(runtime.input().captor(0).is_none());
}

#[test]
fn cursor_left_preserves_captured_drag_until_release_or_focus_loss() {
    use crate::effects::{CursorEffect, CursorShape};
    use crate::input::event::PointerBoundaryKind;
    use std::cell::RefCell;
    use std::rc::Rc;

    let recorded = Rc::new(RefCell::new(Vec::<(PointerPhase, Point)>::new()));
    let hovered = Rc::new(std::cell::Cell::new(false));
    let recorded_cb = Rc::clone(&recorded);
    let hovered_in = Rc::clone(&hovered);
    let hovered_cursor = Rc::clone(&hovered);

    #[allow(clippy::arc_with_non_send_sync)]
    let surface = ExternalSurface::new(42)
        .on_input(Arc::new(move |event, ctx| {
            match event {
                UiEvent::PointerBoundary(b) => {
                    hovered_in.set(b.kind == PointerBoundaryKind::Enter);
                }
                UiEvent::Pointer(p) => {
                    recorded_cb.borrow_mut().push((p.phase, p.position));
                    match p.phase {
                        PointerPhase::Down => ctx.capture_pointer(p.pointer_id),
                        PointerPhase::Up | PointerPhase::Cancel => {
                            ctx.release_pointer(p.pointer_id)
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            crate::input::event_ctx::EventHandled::Handled
        }))
        .cursor_with(Arc::new(move || {
            hovered_cursor.get().then_some(CursorShape::Pointer)
        }));

    let mut runtime = Runtime::new();
    runtime.set_viewport(crate::renderer::Viewport::new(200, 100, 1.0));
    runtime.set_root(surface);
    runtime.update(Instant::now());
    let mut adapter = WinitAdapter::with_scale(1.0);
    let dev = winit::event::DeviceId::dummy();

    // 1. Leave and re-enter window while left button stays held.
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::CursorMoved {
            device_id: dev,
            position: PhysicalPosition::new(10.0, 10.0),
        },
    );
    assert!(hovered.get());
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::MouseInput {
            device_id: dev,
            state: ElementState::Pressed,
            button: MouseButton::Left,
        },
    );
    assert!(runtime.input().captor(0).is_some());

    let leave_fx = adapter.handle_event(&mut runtime, &WindowEvent::CursorLeft { device_id: dev });
    assert!(!hovered.get());
    assert!(runtime.input().hovered().is_none());
    assert_eq!(leave_fx.effects.cursor, Some(CursorEffect::Reset));
    assert!(runtime.input().captor(0).is_some());

    adapter.handle_event(
        &mut runtime,
        &WindowEvent::CursorMoved {
            device_id: dev,
            position: PhysicalPosition::new(-50.0, 10.0),
        },
    );
    adapter.handle_event(&mut runtime, &WindowEvent::CursorEntered { device_id: dev });
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::CursorMoved {
            device_id: dev,
            position: PhysicalPosition::new(80.0, 10.0),
        },
    );
    assert!(hovered.get());
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::MouseInput {
            device_id: dev,
            state: ElementState::Released,
            button: MouseButton::Left,
        },
    );
    assert!(runtime.input().captor(0).is_none());
    assert_eq!(
        *recorded.borrow(),
        vec![
            (PointerPhase::Move, Point::new(10.0, 10.0)),
            (PointerPhase::Down, Point::new(10.0, 10.0)),
            (PointerPhase::Move, Point::new(-50.0, 10.0)),
            (PointerPhase::Move, Point::new(80.0, 10.0)),
            (PointerPhase::Up, Point::new(80.0, 10.0)),
        ]
    );
    recorded.borrow_mut().clear();

    // 2. Releasing outside the window ends the drag cleanly without quarantining Up.
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::CursorMoved {
            device_id: dev,
            position: PhysicalPosition::new(20.0, 20.0),
        },
    );
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::MouseInput {
            device_id: dev,
            state: ElementState::Pressed,
            button: MouseButton::Left,
        },
    );
    adapter.handle_event(&mut runtime, &WindowEvent::CursorLeft { device_id: dev });
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::CursorMoved {
            device_id: dev,
            position: PhysicalPosition::new(-20.0, 20.0),
        },
    );
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::MouseInput {
            device_id: dev,
            state: ElementState::Released,
            button: MouseButton::Left,
        },
    );
    assert!(runtime.input().captor(0).is_none());
    assert_eq!(
        *recorded.borrow(),
        vec![
            (PointerPhase::Move, Point::new(20.0, 20.0)),
            (PointerPhase::Down, Point::new(20.0, 20.0)),
            (PointerPhase::Move, Point::new(-20.0, 20.0)),
            (PointerPhase::Up, Point::new(-20.0, 20.0)),
        ]
    );
    recorded.borrow_mut().clear();

    // 3. Focus loss while dragged outside cancels capture and quarantines the stray release.
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::CursorMoved {
            device_id: dev,
            position: PhysicalPosition::new(30.0, 30.0),
        },
    );
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::MouseInput {
            device_id: dev,
            state: ElementState::Pressed,
            button: MouseButton::Left,
        },
    );
    adapter.handle_event(&mut runtime, &WindowEvent::CursorLeft { device_id: dev });
    adapter.handle_event(&mut runtime, &WindowEvent::Focused(false));
    assert!(runtime.input().captor(0).is_none());
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::MouseInput {
            device_id: dev,
            state: ElementState::Released,
            button: MouseButton::Left,
        },
    );
    assert_eq!(
        *recorded.borrow(),
        vec![
            (PointerPhase::Move, Point::new(30.0, 30.0)),
            (PointerPhase::Down, Point::new(30.0, 30.0)),
            (PointerPhase::Cancel, Point::new(30.0, 30.0)),
        ]
    );
}

#[test]
fn should_keep_poll_when_deferred_effects_are_folded() {
    let mut presenter = WindowPresenter::new(800, 600, 1.0);

    let effects = presenter.fold_effects(RuntimeEffects {
        has_deferred_externals: true,
        control_flow: Some(ControlFlowEffect::Poll),
        ..RuntimeEffects::default()
    });

    assert_eq!(effects.control_flow, Some(ControlFlowEffect::Poll));
    assert!(!effects.request_redraw);
}

#[test]
fn should_retain_forced_present_through_deferred_redraw_lifecycle() {
    let schedule: Arc<ExternalScheduleFn> = Arc::new(|_, _| ExternalScheduleDemand {
        ordinary_present_eligible: false,
        ..ExternalScheduleDemand::empty()
    });
    let mut runtime = Runtime::new();
    runtime.set_root(ExternalSurface::new(91).schedule_with(schedule));
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let armed = presenter.fold_effects(RuntimeEffects {
        request_redraw: true,
        has_deferred_externals: true,
        force_present: true,
        ..RuntimeEffects::default()
    });

    let started = presenter.redraw_requested(&mut runtime, Instant::now());
    let after_consumption = presenter.redraw_requested(&mut runtime, Instant::now());

    assert!(armed.request_redraw);
    assert!(started.has_deferred_externals);
    assert!(started.force_present);
    assert!(!after_consumption.force_present);
}

#[test]
fn should_not_invoke_present_when_eligible_acquisition_is_skipped() {
    // Arrange
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let called = AtomicBool::new(false);

    // Act
    let outcome = presenter.finish_acquisition(
        RuntimeEffects::request_redraw(),
        FrameAcquisition::<&str>::Skipped,
        |_| {
            called.store(true, Ordering::SeqCst);
            Ok(())
        },
    );

    // Assert — timeout/occlusion skip still wins when present is allowed.
    assert!(!called.load(Ordering::SeqCst));
    assert!(!outcome.is_presented());
    assert!(!outcome.is_recovery_required());
    assert!(!outcome.is_fatal());
}

#[test]
fn should_invoke_present_when_deferred_effects_are_forced() {
    // Arrange
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let called = AtomicBool::new(false);
    let effects = RuntimeEffects {
        has_deferred_externals: true,
        force_present: true,
        request_redraw: true,
        ..RuntimeEffects::default()
    };

    // Act
    let outcome = presenter.finish_acquisition(effects, FrameAcquisition::Presented("ok"), |_| {
        called.store(true, Ordering::SeqCst);
        Ok(())
    });

    // Assert
    assert!(called.load(Ordering::SeqCst));
    assert!(outcome.is_presented());
}

#[test]
fn should_not_request_redraw_when_about_to_wait_while_ineligible() {
    use std::time::Duration;

    let schedule: Arc<ExternalScheduleFn> = Arc::new(|_, _| ExternalScheduleDemand {
        redraw_now: true,
        ordinary_present_eligible: false,
        ..ExternalScheduleDemand::empty()
    });
    let mut runtime = Runtime::new();
    runtime.set_root(ExternalSurface::new(2026).schedule_with(schedule));
    let now = Instant::now();
    let _ = runtime.update(now);
    let mut presenter = WindowPresenter::new(800, 600, 1.0);

    let idle = presenter.about_to_wait(&mut runtime, now, None);

    assert!(idle.has_deferred_externals);
    assert!(!idle.request_redraw);
    assert!(!idle.force_present);
    assert_eq!(
        idle.control_flow,
        Some(ControlFlowEffect::WaitUntil(
            now + Duration::from_millis(100)
        ))
    );
}

#[test]
fn should_force_commit_when_about_to_wait_after_recovery_interval() {
    use std::time::Duration;

    let schedule: Arc<ExternalScheduleFn> = Arc::new(|_, _| ExternalScheduleDemand {
        ordinary_present_eligible: false,
        ..ExternalScheduleDemand::empty()
    });
    let mut runtime = Runtime::new();
    runtime.set_root(ExternalSurface::new(2026).schedule_with(schedule));
    let now = Instant::now();
    let _ = runtime.update(now);
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let _ = presenter.about_to_wait(&mut runtime, now, None);

    let due = presenter.about_to_wait(&mut runtime, now + Duration::from_millis(100), None);

    assert!(due.request_redraw);
    assert!(due.force_present);
    assert!(due.has_deferred_externals);
}

#[test]
fn should_request_redraw_and_present_when_about_to_wait_after_matching_disable() {
    // Arrange
    let schedule: Arc<ExternalScheduleFn> = Arc::new(|_, _| ExternalScheduleDemand {
        redraw_now: true,
        ordinary_present_eligible: true,
        ..ExternalScheduleDemand::empty()
    });
    let mut runtime = Runtime::new();
    runtime.set_root(ExternalSurface::new(2026).schedule_with(schedule));
    let mut presenter = WindowPresenter::new(800, 600, 1.0);

    // Act
    let idle = presenter.about_to_wait(&mut runtime, Instant::now(), None);

    // Assert
    assert!(idle.request_redraw);
}

#[test]
fn should_keep_poll_when_about_to_wait_while_externals_are_deferred() {
    use std::time::Duration;

    // Arrange — animation Poll is already folded; the terminal stays ineligible
    let schedule: Arc<ExternalScheduleFn> = Arc::new(|_, _| ExternalScheduleDemand {
        ordinary_present_eligible: false,
        ..ExternalScheduleDemand::empty()
    });
    let mut runtime = Runtime::new();
    runtime.set_root(ExternalSurface::new(2026).schedule_with(schedule));
    let now = Instant::now();
    let _ = runtime.update(now);
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let _ = presenter.fold_effects(RuntimeEffects {
        has_deferred_externals: true,
        control_flow: Some(ControlFlowEffect::Poll),
        ..RuntimeEffects::default()
    });

    // Act
    let idle = presenter.about_to_wait(&mut runtime, now, None);

    // Assert — recovery WaitUntil must not demote widget Poll
    assert_eq!(idle.control_flow, Some(ControlFlowEffect::Poll));
    assert_ne!(
        idle.control_flow,
        Some(ControlFlowEffect::WaitUntil(
            now + Duration::from_millis(100)
        ))
    );
    assert!(idle.has_deferred_externals);
    assert!(!idle.force_present);
}

#[test]
fn should_arm_widget_redraw_when_folding_redraw_while_externals_are_deferred() {
    // Arrange
    let schedule: Arc<ExternalScheduleFn> = Arc::new(|_, _| ExternalScheduleDemand {
        ordinary_present_eligible: false,
        ..ExternalScheduleDemand::empty()
    });
    let mut runtime = Runtime::new();
    runtime.set_root(ExternalSurface::new(2026).schedule_with(schedule));
    let now = Instant::now();
    let _ = runtime.update(now);
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let _ = presenter.about_to_wait(&mut runtime, now, None);

    // Act — widget dirtiness arrives without a fresh schedule collect
    let widget = presenter.fold_effects(RuntimeEffects::request_redraw());

    // Assert
    assert!(widget.request_redraw);
    assert!(widget.has_deferred_externals);
}

#[test]
fn should_cancel_recovery_and_present_when_schedule_becomes_eligible() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    let eligible = Arc::new(AtomicBool::new(false));
    let redraw = Arc::new(AtomicBool::new(false));
    let schedule = {
        let eligible = Arc::clone(&eligible);
        let redraw = Arc::clone(&redraw);
        Arc::new(move |_, _| ExternalScheduleDemand {
            redraw_now: redraw.load(Ordering::SeqCst),
            ordinary_present_eligible: eligible.load(Ordering::SeqCst),
            deadline: None,
        })
    };
    let mut runtime = Runtime::new();
    runtime.set_root(ExternalSurface::new(2026).schedule_with(schedule));
    let now = Instant::now();
    let _ = runtime.update(now);
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let armed = presenter.about_to_wait(&mut runtime, now, None);
    assert!(armed.has_deferred_externals);
    assert!(!armed.request_redraw);
    assert_eq!(
        armed.control_flow,
        Some(ControlFlowEffect::WaitUntil(
            now + Duration::from_millis(100)
        ))
    );

    eligible.store(true, Ordering::SeqCst);
    redraw.store(true, Ordering::SeqCst);
    let released = presenter.about_to_wait(&mut runtime, now, None);

    assert!(!released.has_deferred_externals);
    assert!(!released.force_present);
    assert!(released.request_redraw);
    assert_ne!(
        released.control_flow,
        Some(ControlFlowEffect::WaitUntil(
            now + Duration::from_millis(100)
        ))
    );
}

#[test]
fn should_not_busy_wait_when_schedule_becomes_eligible_while_not_drawable() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let eligible = Arc::new(AtomicBool::new(false));
    let schedule = {
        let eligible = Arc::clone(&eligible);
        Arc::new(move |_, _| ExternalScheduleDemand {
            ordinary_present_eligible: eligible.load(Ordering::SeqCst),
            ..ExternalScheduleDemand::empty()
        })
    };
    let mut runtime = Runtime::new();
    runtime.set_root(ExternalSurface::new(2026).schedule_with(schedule));
    let now = Instant::now();
    let _ = runtime.update(now);
    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let _ = presenter.about_to_wait(&mut runtime, now, None);
    let _ = presenter.set_drawable(false);

    eligible.store(true, Ordering::SeqCst);
    let idle = presenter.about_to_wait(&mut runtime, now, None);

    assert!(!idle.has_deferred_externals);
    assert!(!idle.force_present);
    assert_ne!(idle.control_flow, Some(ControlFlowEffect::Poll));
    let restored = presenter.set_drawable(true);
    assert!(!restored.force_present);
}

#[test]
fn rich_keyboard_metadata_captures_repeat_location_modifiers_locks_text_and_alt_keys() {
    use winit::keyboard::{KeyCode, PhysicalKey};

    let mut adapter = WinitAdapter::new();
    let mut runtime = Runtime::new();
    let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded_sink = Arc::clone(&recorded);
    runtime.set_root(
        ExternalSurface::new(901).on_input(Arc::new(move |event, _| {
            recorded_sink.lock().unwrap().push(event.clone());
            crate::input::event_ctx::EventHandled::Handled
        })),
    );
    runtime.update(Instant::now());
    assert!(runtime.focus_first_focusable());
    runtime.update(Instant::now());
    recorded.lock().unwrap().clear();

    // Standalone left/right modifier and lock keys preserve location and lock states.
    for (named, loc, expected_key, expected_loc) in [
        (
            NamedKey::Shift,
            KeyLocation::Left,
            WidgetKey::ShiftLeft,
            WidgetKeyLocation::Left,
        ),
        (
            NamedKey::Shift,
            KeyLocation::Right,
            WidgetKey::ShiftRight,
            WidgetKeyLocation::Right,
        ),
        (
            NamedKey::Control,
            KeyLocation::Left,
            WidgetKey::ControlLeft,
            WidgetKeyLocation::Left,
        ),
        (
            NamedKey::Control,
            KeyLocation::Right,
            WidgetKey::ControlRight,
            WidgetKeyLocation::Right,
        ),
        (
            NamedKey::Alt,
            KeyLocation::Left,
            WidgetKey::AltLeft,
            WidgetKeyLocation::Left,
        ),
        (
            NamedKey::Alt,
            KeyLocation::Right,
            WidgetKey::AltRight,
            WidgetKeyLocation::Right,
        ),
        (
            NamedKey::Super,
            KeyLocation::Left,
            WidgetKey::SuperLeft,
            WidgetKeyLocation::Left,
        ),
        (
            NamedKey::Meta,
            KeyLocation::Right,
            WidgetKey::SuperRight,
            WidgetKeyLocation::Right,
        ),
        (
            NamedKey::CapsLock,
            KeyLocation::Standard,
            WidgetKey::CapsLock,
            WidgetKeyLocation::Standard,
        ),
        (
            NamedKey::NumLock,
            KeyLocation::Standard,
            WidgetKey::NumLock,
            WidgetKeyLocation::Standard,
        ),
    ] {
        adapter.handle_keyboard_input_with_metadata(
            &mut runtime,
            &Key::Named(named),
            ElementState::Pressed,
            loc,
            NativeKeyboardMetadata {
                caps_lock: true,
                num_lock: true,
                ..NativeKeyboardMetadata::default()
            },
        );
        let events = std::mem::take(&mut *recorded.lock().unwrap());
        assert_eq!(
            events,
            vec![UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: expected_key,
                modifiers: Modifiers::default(),
                metadata: KeyMetadata {
                    location: expected_loc,
                    caps_lock: true,
                    num_lock: true,
                    ..KeyMetadata::default()
                },
            })]
        );
    }

    // Shift+1 -> '!' captures unshifted_key='1', shifted_key='!', base_layout_key='1', text="!", repeat=true.
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::ModifiersChanged(ModifiersState::SHIFT.into()),
    );
    adapter.handle_keyboard_input_with_metadata(
        &mut runtime,
        &Key::Character("!".into()),
        ElementState::Pressed,
        KeyLocation::Standard,
        NativeKeyboardMetadata {
            repeat: true,
            key_without_modifiers: Some(Key::Character("1".into())),
            physical_key: Some(PhysicalKey::Code(KeyCode::Digit1)),
            text: Some("!".into()),
            caps_lock: false,
            num_lock: true,
            ..NativeKeyboardMetadata::default()
        },
    );
    let events = std::mem::take(&mut *recorded.lock().unwrap());
    assert_eq!(
        events,
        vec![UiEvent::Keyboard(KeyboardEvent::KeyDown {
            key: WidgetKey::Character('!'),
            modifiers: Modifiers {
                shift: true,
                ..Modifiers::default()
            },
            metadata: KeyMetadata {
                repeat: true,
                location: WidgetKeyLocation::Standard,
                unshifted_key: Some('1'),
                shifted_key: Some('!'),
                base_layout_key: Some('1'),
                text: Some("!".into()),
                caps_lock: false,
                num_lock: true,
            },
        })]
    );

    // Control-only text (e.g., Ctrl+a producing "\x01") is filtered out of associated text,
    // and KeyUp clears repeat and associated text while preserving base_layout_key.
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::ModifiersChanged(ModifiersState::CONTROL.into()),
    );
    adapter.handle_keyboard_input_with_metadata(
        &mut runtime,
        &Key::Character("a".into()),
        ElementState::Pressed,
        KeyLocation::Standard,
        NativeKeyboardMetadata {
            repeat: false,
            key_without_modifiers: Some(Key::Character("a".into())),
            physical_key: Some(PhysicalKey::Code(KeyCode::KeyA)),
            text: Some("\x01".into()),
            ..NativeKeyboardMetadata::default()
        },
    );
    adapter.handle_keyboard_input_with_metadata(
        &mut runtime,
        &Key::Character("с".into()),
        ElementState::Released,
        KeyLocation::Numpad,
        NativeKeyboardMetadata {
            repeat: true,
            key_without_modifiers: Some(Key::Character("с".into())),
            physical_key: Some(PhysicalKey::Code(KeyCode::KeyC)),
            text: Some("с".into()),
            ..NativeKeyboardMetadata::default()
        },
    );
    let events = std::mem::take(&mut *recorded.lock().unwrap());
    assert_eq!(
        events,
        vec![
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: WidgetKey::Character('a'),
                modifiers: Modifiers {
                    ctrl: true,
                    ..Modifiers::default()
                },
                metadata: KeyMetadata {
                    base_layout_key: Some('a'),
                    text: None,
                    ..KeyMetadata::default()
                },
            }),
            UiEvent::Keyboard(KeyboardEvent::KeyUp {
                key: WidgetKey::NumpadCharacter('с'),
                modifiers: Modifiers {
                    ctrl: true,
                    ..Modifiers::default()
                },
                metadata: KeyMetadata {
                    repeat: false,
                    location: WidgetKeyLocation::Numpad,
                    base_layout_key: Some('c'),
                    text: None,
                    ..KeyMetadata::default()
                },
            }),
        ]
    );
}

#[test]
fn should_strip_synthetic_ctrl_alt_for_windows_altgr_characters_and_preserve_real_ctrl_alt_chords()
{
    use winit::keyboard::{KeyCode, PhysicalKey};

    let (mut runtime, recorded) = {
        let mut runtime = Runtime::new();
        let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded_sink = Arc::clone(&recorded);
        runtime.set_root(ExternalSurface::new(88).on_input(Arc::new(move |event, _| {
            recorded_sink.lock().unwrap().push(event.clone());
            crate::input::event_ctx::EventHandled::Handled
        })));
        runtime.update(Instant::now());
        assert!(runtime.focus_first_focusable());
        runtime.update(Instant::now());
        recorded.lock().unwrap().clear();
        (runtime, recorded)
    };
    let mut adapter = WinitAdapter::new();
    adapter.handle_event(&mut runtime, &WindowEvent::Focused(true));
    recorded.lock().unwrap().clear();

    // Windows AltGr+Q on German layout reports CONTROL | ALT plus printable "@".
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::ModifiersChanged((ModifiersState::CONTROL | ModifiersState::ALT).into()),
    );
    adapter.handle_keyboard_input_with_metadata(
        &mut runtime,
        &Key::Character("@".into()),
        ElementState::Pressed,
        KeyLocation::Standard,
        NativeKeyboardMetadata {
            repeat: false,
            key_without_modifiers: Some(Key::Character("q".into())),
            physical_key: Some(PhysicalKey::Code(KeyCode::KeyQ)),
            text: Some("@".into()),
            ..NativeKeyboardMetadata::default()
        },
    );
    adapter.handle_keyboard_input_with_metadata(
        &mut runtime,
        &Key::Character("@".into()),
        ElementState::Released,
        KeyLocation::Standard,
        NativeKeyboardMetadata {
            repeat: false,
            key_without_modifiers: Some(Key::Character("q".into())),
            physical_key: Some(PhysicalKey::Code(KeyCode::KeyQ)),
            text: None,
            ..NativeKeyboardMetadata::default()
        },
    );

    // Real Ctrl+Alt+A has either no text or control-only text ("\x01") and must retain ctrl + alt.
    adapter.handle_keyboard_input_with_metadata(
        &mut runtime,
        &Key::Character("a".into()),
        ElementState::Pressed,
        KeyLocation::Standard,
        NativeKeyboardMetadata {
            repeat: false,
            key_without_modifiers: Some(Key::Character("a".into())),
            physical_key: Some(PhysicalKey::Code(KeyCode::KeyA)),
            text: Some("\x01".into()),
            ..NativeKeyboardMetadata::default()
        },
    );
    adapter.handle_keyboard_input_with_metadata(
        &mut runtime,
        &Key::Character("a".into()),
        ElementState::Released,
        KeyLocation::Standard,
        NativeKeyboardMetadata {
            repeat: false,
            key_without_modifiers: Some(Key::Character("a".into())),
            physical_key: Some(PhysicalKey::Code(KeyCode::KeyA)),
            text: None,
            ..NativeKeyboardMetadata::default()
        },
    );

    let events = std::mem::take(&mut *recorded.lock().unwrap());
    assert_eq!(
        events,
        vec![
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: WidgetKey::Character('@'),
                modifiers: Modifiers::default(),
                metadata: KeyMetadata {
                    base_layout_key: Some('q'),
                    text: Some("@".into()),
                    ..KeyMetadata::default()
                },
            }),
            UiEvent::Keyboard(KeyboardEvent::KeyUp {
                key: WidgetKey::Character('@'),
                modifiers: Modifiers::default(),
                metadata: KeyMetadata {
                    base_layout_key: Some('q'),
                    ..KeyMetadata::default()
                },
            }),
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: WidgetKey::Character('a'),
                modifiers: Modifiers {
                    ctrl: true,
                    alt: true,
                    ..Modifiers::default()
                },
                metadata: KeyMetadata {
                    base_layout_key: Some('a'),
                    text: None,
                    ..KeyMetadata::default()
                },
            }),
            UiEvent::Keyboard(KeyboardEvent::KeyUp {
                key: WidgetKey::Character('a'),
                modifiers: Modifiers {
                    ctrl: true,
                    alt: true,
                    ..Modifiers::default()
                },
                metadata: KeyMetadata {
                    base_layout_key: Some('a'),
                    ..KeyMetadata::default()
                },
            }),
        ]
    );

    // Focus loss clears local modifier and IME composition state on WinitAdapter.
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::ModifiersChanged((ModifiersState::CONTROL | ModifiersState::ALT).into()),
    );
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::Ime(winit::event::Ime::Preedit("ni".into(), Some((0, 2)))),
    );
    assert!(adapter.ime_composing);
    adapter.handle_event(&mut runtime, &WindowEvent::Focused(false));
    assert_eq!(adapter.modifiers(), ModifiersState::empty());
    assert!(!adapter.ime_composing);
}

#[test]
fn about_to_wait_skips_redundant_runtime_update_when_drawable_redraw_is_already_pending() {
    use crate::animation::{Curve, TransitionSpec};
    use crate::signal::Signal;
    use crate::view::{BuildCx, Component, View};
    use crate::widgets::SizedBox;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    struct AnimatedProbe {
        target: Signal<f32>,
        builds: Rc<Cell<u32>>,
    }

    impl Component for AnimatedProbe {
        fn build(&self, cx: &mut BuildCx) -> View {
            self.builds.set(self.builds.get() + 1);
            cx.track(&self.target);
            let value = *self.target.read();
            let anim = cx.use_animated_f32(
                value,
                TransitionSpec::tween(Duration::from_millis(200), Curve::Linear),
            );
            let width = 56.0 + anim.value() * 144.0;
            SizedBox::new(crate::layout::Size::new(width, 40.0))
                .expect("valid probe box")
                .build(cx)
        }
    }

    let builds = Rc::new(Cell::new(0));
    let target = Signal::new(0.0);
    let mut runtime = Runtime::new();
    runtime.set_viewport(crate::renderer::Viewport::new(800, 600, 1.0));
    runtime.set_root(AnimatedProbe {
        target: target.clone(),
        builds: Rc::clone(&builds),
    });

    let mut presenter = WindowPresenter::new(800, 600, 1.0);
    let t0 = Instant::now();
    let _ = presenter.fold_effects(runtime.update(t0));
    assert_eq!(builds.get(), 1);

    // Trigger an active Poll animation and start the frame.
    target.set(1.0);
    let started = presenter.redraw_requested(&mut runtime, t0 + Duration::from_millis(16));
    assert_eq!(started.control_flow, Some(ControlFlowEffect::Poll));
    let completed = presenter.frame_completed(t0 + Duration::from_millis(16));
    assert!(completed.request_redraw);
    assert_eq!(completed.control_flow, Some(ControlFlowEffect::Poll));

    // Simulate two Poll-loop AboutToWait spins before RedrawRequested arrives.
    builds.set(0);
    let wait1 = presenter.about_to_wait(&mut runtime, t0 + Duration::from_millis(17), None);
    let wait2 = presenter.about_to_wait(&mut runtime, t0 + Duration::from_millis(18), None);
    assert_eq!(
        builds.get(),
        0,
        "AboutToWait must not run redundant runtime.update while redraw_pending is true"
    );
    assert!(!wait1.request_redraw);
    assert!(!wait2.request_redraw);
    assert_eq!(wait1.control_flow, Some(ControlFlowEffect::Poll));
    assert_eq!(wait2.control_flow, Some(ControlFlowEffect::Poll));

    // The actual RedrawRequested performs the single per-frame update.
    let _ = presenter.redraw_requested(&mut runtime, t0 + Duration::from_millis(32));
    assert_eq!(builds.get(), 1);

    // Once redraw_pending is cleared at idle, a dirty signal wakeup in about_to_wait still runs update.
    let _ = presenter.redraw_requested(&mut runtime, t0 + Duration::from_millis(250));
    let idle_done = presenter.frame_completed(t0 + Duration::from_millis(250));
    assert_eq!(idle_done.control_flow, Some(ControlFlowEffect::Wait));
    builds.set(0);
    target.set(0.0);
    let idle_wait = presenter.about_to_wait(&mut runtime, t0 + Duration::from_millis(260), None);
    assert_eq!(builds.get(), 1);
    assert!(idle_wait.request_redraw);
}

#[test]
fn injected_vk_packet_unicode_events_map_to_keyboard_and_ime_events() {
    use winit::keyboard::{NativeKey, NativeKeyCode, PhysicalKey};

    let (mut runtime, recorded) = {
        let mut runtime = Runtime::new();
        let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded_sink = Arc::clone(&recorded);
        runtime.set_root(ExternalSurface::new(89).on_input(Arc::new(move |event, _| {
            recorded_sink.lock().unwrap().push(event.clone());
            crate::input::event_ctx::EventHandled::Handled
        })));
        runtime.update(Instant::now());
        assert!(runtime.focus_first_focusable());
        runtime.update(Instant::now());
        recorded.lock().unwrap().clear();
        (runtime, recorded)
    };
    let mut adapter = WinitAdapter::new();
    adapter.handle_event(&mut runtime, &WindowEvent::Focused(true));
    recorded.lock().unwrap().clear();

    let vk_packet = Key::Unidentified(NativeKey::Windows(0xE7));
    let zero_physical = Some(PhysicalKey::Unidentified(NativeKeyCode::Windows(0)));

    // Single ASCII character, CJK character, space, and multi-char Unicode packet.
    for text in ["a", "中", " ", "你好"] {
        let outcome = adapter.handle_keyboard_input_with_metadata(
            &mut runtime,
            &vk_packet,
            ElementState::Pressed,
            KeyLocation::Standard,
            NativeKeyboardMetadata {
                physical_key: zero_physical,
                key_without_modifiers: Some(vk_packet.clone()),
                text: Some(text.into()),
                ..NativeKeyboardMetadata::default()
            },
        );
        assert!(outcome.is_handled(), "text={text:?}");
    }

    // Control character Unicode packets without chord modifiers.
    for ctrl_text in ["\r", "\n", "\t", "\x08", "\x1b"] {
        let outcome = adapter.handle_keyboard_input_with_metadata(
            &mut runtime,
            &vk_packet,
            ElementState::Pressed,
            KeyLocation::Standard,
            NativeKeyboardMetadata {
                physical_key: zero_physical,
                key_without_modifiers: Some(vk_packet.clone()),
                text: Some(ctrl_text.into()),
                ..NativeKeyboardMetadata::default()
            },
        );
        assert!(outcome.is_handled(), "ctrl_text={ctrl_text:?}");
    }

    // VK_PACKET release has text: None and remains unhandled when key_without_modifiers is unidentified.
    let release = adapter.handle_keyboard_input_with_metadata(
        &mut runtime,
        &vk_packet,
        ElementState::Released,
        KeyLocation::Standard,
        NativeKeyboardMetadata {
            physical_key: zero_physical,
            key_without_modifiers: Some(vk_packet.clone()),
            text: None,
            ..NativeKeyboardMetadata::default()
        },
    );
    assert!(!release.is_handled());

    let events = std::mem::take(&mut *recorded.lock().unwrap());
    assert_eq!(
        events,
        vec![
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: WidgetKey::Character('a'),
                modifiers: Modifiers::default(),
                metadata: KeyMetadata {
                    text: Some("a".into()),
                    ..KeyMetadata::default()
                },
            }),
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: WidgetKey::Character('中'),
                modifiers: Modifiers::default(),
                metadata: KeyMetadata {
                    text: Some("中".into()),
                    ..KeyMetadata::default()
                },
            }),
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: WidgetKey::Space,
                modifiers: Modifiers::default(),
                metadata: KeyMetadata {
                    text: Some(" ".into()),
                    ..KeyMetadata::default()
                },
            }),
            UiEvent::Keyboard(KeyboardEvent::Ime("你好".into())),
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: WidgetKey::Enter,
                modifiers: Modifiers::default(),
                metadata: KeyMetadata::default(),
            }),
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: WidgetKey::Enter,
                modifiers: Modifiers::default(),
                metadata: KeyMetadata::default(),
            }),
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: WidgetKey::Tab,
                modifiers: Modifiers::default(),
                metadata: KeyMetadata::default(),
            }),
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: WidgetKey::Backspace,
                modifiers: Modifiers::default(),
                metadata: KeyMetadata::default(),
            }),
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: WidgetKey::Escape,
                modifiers: Modifiers::default(),
                metadata: KeyMetadata::default(),
            }),
        ]
    );
}

#[test]
fn unidentified_key_without_wm_char_recovers_from_key_without_modifiers_and_ignores_dead_unknown() {
    use winit::keyboard::{KeyCode, NativeKey, PhysicalKey};

    let (mut runtime, recorded) = {
        let mut runtime = Runtime::new();
        let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded_sink = Arc::clone(&recorded);
        runtime.set_root(ExternalSurface::new(90).on_input(Arc::new(move |event, _| {
            recorded_sink.lock().unwrap().push(event.clone());
            crate::input::event_ctx::EventHandled::Handled
        })));
        runtime.update(Instant::now());
        assert!(runtime.focus_first_focusable());
        runtime.update(Instant::now());
        recorded.lock().unwrap().clear();
        (runtime, recorded)
    };
    let mut adapter = WinitAdapter::new();
    adapter.handle_event(&mut runtime, &WindowEvent::Focused(true));
    recorded.lock().unwrap().clear();

    let unid_a = Key::Unidentified(NativeKey::Windows(0x41));
    let phys_a = Some(PhysicalKey::Code(KeyCode::KeyA));
    let base_a = Some(Key::Character("a".into()));

    // Plain press without WM_CHAR.
    assert!(
        adapter
            .handle_keyboard_input_with_metadata(
                &mut runtime,
                &unid_a,
                ElementState::Pressed,
                KeyLocation::Standard,
                NativeKeyboardMetadata {
                    key_without_modifiers: base_a.clone(),
                    physical_key: phys_a,
                    ..NativeKeyboardMetadata::default()
                },
            )
            .is_handled()
    );

    // Shift+a without WM_CHAR -> 'A' with unshifted/shifted metadata.
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::ModifiersChanged(ModifiersState::SHIFT.into()),
    );
    assert!(
        adapter
            .handle_keyboard_input_with_metadata(
                &mut runtime,
                &unid_a,
                ElementState::Pressed,
                KeyLocation::Standard,
                NativeKeyboardMetadata {
                    key_without_modifiers: base_a.clone(),
                    physical_key: phys_a,
                    ..NativeKeyboardMetadata::default()
                },
            )
            .is_handled()
    );

    // CapsLock without Shift -> 'A' with caps_lock=true and unshifted_key='a'.
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::ModifiersChanged(ModifiersState::empty().into()),
    );
    assert!(
        adapter
            .handle_keyboard_input_with_metadata(
                &mut runtime,
                &unid_a,
                ElementState::Pressed,
                KeyLocation::Standard,
                NativeKeyboardMetadata {
                    key_without_modifiers: base_a.clone(),
                    physical_key: phys_a,
                    caps_lock: true,
                    ..NativeKeyboardMetadata::default()
                },
            )
            .is_handled()
    );

    // Ctrl+A without WM_CHAR -> lowercase 'a' with ctrl=true and no printable text.
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::ModifiersChanged(ModifiersState::CONTROL.into()),
    );
    assert!(
        adapter
            .handle_keyboard_input_with_metadata(
                &mut runtime,
                &unid_a,
                ElementState::Pressed,
                KeyLocation::Standard,
                NativeKeyboardMetadata {
                    key_without_modifiers: base_a.clone(),
                    physical_key: phys_a,
                    ..NativeKeyboardMetadata::default()
                },
            )
            .is_handled()
    );

    // KeyUp without WM_CHAR.
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::ModifiersChanged(ModifiersState::empty().into()),
    );
    assert!(
        adapter
            .handle_keyboard_input_with_metadata(
                &mut runtime,
                &unid_a,
                ElementState::Released,
                KeyLocation::Standard,
                NativeKeyboardMetadata {
                    key_without_modifiers: base_a.clone(),
                    physical_key: phys_a,
                    ..NativeKeyboardMetadata::default()
                },
            )
            .is_handled()
    );

    // IME composing suppresses fallback Key::Character just like normal Key::Character.
    adapter.handle_event(
        &mut runtime,
        &WindowEvent::Ime(winit::event::Ime::Preedit("ni".into(), Some((0, 2)))),
    );
    let suppressed = adapter.handle_keyboard_input_with_metadata(
        &mut runtime,
        &unid_a,
        ElementState::Pressed,
        KeyLocation::Standard,
        NativeKeyboardMetadata {
            key_without_modifiers: base_a.clone(),
            physical_key: phys_a,
            ..NativeKeyboardMetadata::default()
        },
    );
    assert!(suppressed.is_handled());

    // Dead, Process, and truly unknown Unidentified events remain unhandled / not dispatched.
    assert!(
        !adapter
            .handle_keyboard_input_with_metadata(
                &mut runtime,
                &Key::Dead(Some('^')),
                ElementState::Pressed,
                KeyLocation::Standard,
                NativeKeyboardMetadata {
                    key_without_modifiers: base_a,
                    physical_key: phys_a,
                    ..NativeKeyboardMetadata::default()
                },
            )
            .is_handled()
    );
    assert!(
        !adapter
            .handle_keyboard_input_with_metadata(
                &mut runtime,
                &Key::Named(NamedKey::Process),
                ElementState::Pressed,
                KeyLocation::Standard,
                NativeKeyboardMetadata::default(),
            )
            .is_handled()
    );
    assert!(
        !adapter
            .handle_keyboard_input_with_metadata(
                &mut runtime,
                &Key::Unidentified(NativeKey::Windows(0xFF)),
                ElementState::Pressed,
                KeyLocation::Standard,
                NativeKeyboardMetadata {
                    key_without_modifiers: Some(Key::Unidentified(NativeKey::Windows(0xFF))),
                    ..NativeKeyboardMetadata::default()
                },
            )
            .is_handled()
    );

    let events = std::mem::take(&mut *recorded.lock().unwrap());
    assert_eq!(
        events,
        vec![
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: WidgetKey::Character('a'),
                modifiers: Modifiers::default(),
                metadata: KeyMetadata {
                    base_layout_key: Some('a'),
                    text: Some("a".into()),
                    ..KeyMetadata::default()
                },
            }),
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: WidgetKey::Character('A'),
                modifiers: Modifiers {
                    shift: true,
                    ..Modifiers::default()
                },
                metadata: KeyMetadata {
                    unshifted_key: Some('a'),
                    shifted_key: Some('A'),
                    base_layout_key: Some('a'),
                    text: Some("A".into()),
                    ..KeyMetadata::default()
                },
            }),
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: WidgetKey::Character('A'),
                modifiers: Modifiers::default(),
                metadata: KeyMetadata {
                    unshifted_key: Some('a'),
                    base_layout_key: Some('a'),
                    text: Some("A".into()),
                    caps_lock: true,
                    ..KeyMetadata::default()
                },
            }),
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: WidgetKey::Character('a'),
                modifiers: Modifiers {
                    ctrl: true,
                    ..Modifiers::default()
                },
                metadata: KeyMetadata {
                    base_layout_key: Some('a'),
                    text: None,
                    ..KeyMetadata::default()
                },
            }),
            UiEvent::Keyboard(KeyboardEvent::KeyUp {
                key: WidgetKey::Character('a'),
                modifiers: Modifiers::default(),
                metadata: KeyMetadata {
                    base_layout_key: Some('a'),
                    ..KeyMetadata::default()
                },
            }),
            UiEvent::ImePreedit(crate::input::event::ImePreedit::new("ni", Some((0, 2)))),
        ]
    );
}
