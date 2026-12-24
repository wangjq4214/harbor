use super::*;

#[test]
fn mouse_tracking_modes_are_independent_prioritized_and_reset_by_ris() {
    let mut screen = Screen::new(2, 8);

    for mode in [1000, 1002, 1003, 1006] {
        assert_eq!(screen.mode_status(true, mode), ModeStatus::Reset);
    }
    assert_eq!(
        screen.input_modes().mouse_tracking,
        crate::model::MouseTrackingMode::Disabled
    );

    for order in [
        [1000, 1002, 1003],
        [1000, 1003, 1002],
        [1002, 1000, 1003],
        [1002, 1003, 1000],
        [1003, 1000, 1002],
        [1003, 1002, 1000],
    ] {
        let mut ordered = Screen::new(2, 8);
        for mode in order {
            ordered.set_private_mode(mode, true);
        }
        assert_eq!(
            ordered.input_modes().mouse_tracking,
            crate::model::MouseTrackingMode::AnyMotion
        );
    }

    for mode in [1002, 1000, 1003, 1006] {
        screen.set_private_mode(mode, true);
    }
    assert_eq!(
        screen.input_modes().mouse_tracking,
        crate::model::MouseTrackingMode::AnyMotion
    );
    for mode in [1000, 1002, 1003, 1006] {
        assert_eq!(screen.mode_status(true, mode), ModeStatus::Set);
    }

    screen.set_private_mode(1000, false);
    assert_eq!(screen.mode_status(true, 1000), ModeStatus::Reset);
    assert_eq!(
        screen.input_modes().mouse_tracking,
        crate::model::MouseTrackingMode::AnyMotion
    );
    screen.set_private_mode(1003, false);
    assert_eq!(
        screen.input_modes().mouse_tracking,
        crate::model::MouseTrackingMode::ButtonMotion
    );

    screen.reset_display();
    assert_eq!(screen.input_modes(), crate::input::InputModes::default());
    for mode in [1000, 1002, 1003, 1006] {
        assert_eq!(screen.mode_status(true, mode), ModeStatus::Reset);
    }
}

#[test]
fn should_reset_focus_reporting_only_on_hard_reset() {
    let mut screen = Screen::new(2, 8);
    screen.set_private_mode(1004, true);
    assert!(screen.observe_focus(crate::input::TerminalFocusEvent::Lost));

    screen.soft_reset();
    assert_eq!(screen.mode_status(true, 1004), ModeStatus::Set);
    assert!(!screen.observe_focus(crate::input::TerminalFocusEvent::Lost));

    screen.reset_display();
    assert_eq!(screen.mode_status(true, 1004), ModeStatus::Reset);
    screen.set_private_mode(1004, true);
    assert!(
        screen.observe_focus(crate::input::TerminalFocusEvent::Lost),
        "RIS must clear the observed focus baseline"
    );
}

#[test]
fn should_be_eligible_when_synchronized_output_is_default() {
    // Arrange
    let screen = Screen::new(2, 8);

    // Act
    let eligible = screen.ordinary_present_eligible();
    let status = screen.mode_status(true, 2026);

    // Assert
    assert!(eligible);
    assert_eq!(status, ModeStatus::Reset);
    assert_ne!(status, ModeStatus::Unknown);
}

#[test]
fn should_be_ineligible_when_private_mode_2026_is_enabled() {
    // Arrange
    let mut screen = Screen::new(2, 8);

    // Act
    screen.set_private_mode(2026, true);

    // Assert
    assert!(!screen.ordinary_present_eligible());
    assert_eq!(screen.mode_status(true, 2026), ModeStatus::Set);
    assert_ne!(screen.mode_status(true, 2026), ModeStatus::Unknown);
}

#[test]
fn should_restore_eligibility_when_private_mode_2026_is_disabled() {
    // Arrange
    let mut screen = Screen::new(2, 8);
    screen.set_private_mode(2026, true);

    // Act
    screen.set_private_mode(2026, false);

    // Assert
    assert!(screen.ordinary_present_eligible());
    assert_eq!(screen.mode_status(true, 2026), ModeStatus::Reset);
}

#[test]
fn should_keep_set_when_one_disable_leaves_2026_nested() {
    // Arrange
    let mut screen = Screen::new(2, 8);
    screen.set_private_mode(2026, true);
    screen.set_private_mode(2026, true);

    // Act
    screen.set_private_mode(2026, false);

    // Assert
    assert!(!screen.ordinary_present_eligible());
    assert_eq!(screen.mode_status(true, 2026), ModeStatus::Set);
}

#[test]
fn should_keep_eligible_when_2026_is_disabled_at_zero() {
    // Arrange
    let mut screen = Screen::new(2, 8);

    // Act
    screen.set_private_mode(2026, false);
    screen.set_private_mode(2026, false);

    // Assert
    assert!(screen.ordinary_present_eligible());
    assert_eq!(screen.mode_status(true, 2026), ModeStatus::Reset);
}

#[test]
fn should_restore_eligibility_when_reset_display_clears_nested_2026() {
    // Arrange
    let mut screen = Screen::new(2, 8);
    screen.set_private_mode(2026, true);
    screen.set_private_mode(2026, true);
    screen.write_char('x');

    // Act
    screen.reset_display();

    // Assert
    assert!(screen.ordinary_present_eligible());
    assert_eq!(screen.mode_status(true, 2026), ModeStatus::Reset);
}

#[test]
fn should_keep_set_when_soft_reset_leaves_nested_2026() {
    // Arrange
    let mut screen = Screen::new(2, 8);
    screen.set_private_mode(2026, true);
    screen.write_char('x');

    // Act
    screen.soft_reset();

    // Assert
    assert!(!screen.ordinary_present_eligible());
    assert_eq!(screen.mode_status(true, 2026), ModeStatus::Set);
    assert!(screen.row_text(0).contains('x'));
}

#[test]
fn should_keep_cells_when_clear_synchronized_output_releases_suppression() {
    // Arrange
    let mut screen = Screen::new(2, 8);
    screen.set_private_mode(2026, true);
    screen.write_char('x');

    // Act
    screen.clear_synchronized_output();

    // Assert
    assert!(screen.ordinary_present_eligible());
    assert_eq!(screen.mode_status(true, 2026), ModeStatus::Reset);
    assert!(screen.row_text(0).contains('x'));
}

#[test]
fn should_keep_eligible_when_reset_display_while_already_reset() {
    // Arrange
    let mut screen = Screen::new(2, 8);

    // Act
    screen.reset_display();

    // Assert
    assert!(screen.ordinary_present_eligible());
    assert_eq!(screen.mode_status(true, 2026), ModeStatus::Reset);
}

#[test]
fn should_keep_set_when_soft_reset_leaves_depth_two_2026() {
    // Arrange
    let mut screen = Screen::new(2, 8);
    screen.set_private_mode(2026, true);
    screen.set_private_mode(2026, true);
    screen.write_char('x');

    // Act
    screen.soft_reset();

    // Assert
    assert!(!screen.ordinary_present_eligible());
    assert_eq!(screen.mode_status(true, 2026), ModeStatus::Set);
    assert!(screen.row_text(0).contains('x'));
}

#[test]
fn should_keep_cells_when_clear_synchronized_output_releases_nested_suppression() {
    // Arrange
    let mut screen = Screen::new(2, 8);
    screen.set_private_mode(2026, true);
    screen.set_private_mode(2026, true);
    screen.write_char('x');

    // Act
    screen.clear_synchronized_output();

    // Assert
    assert!(screen.ordinary_present_eligible());
    assert_eq!(screen.mode_status(true, 2026), ModeStatus::Reset);
    assert!(screen.row_text(0).contains('x'));
}

#[test]
fn kitty_keyboard_push_pop_set_and_masking_semantics() {
    let mut screen = Screen::new(4, 16);
    let mut parser = TerminalParser::default();

    assert_eq!(screen.kitty_keyboard_raw_flags(), 0);
    assert_eq!(screen.kitty_keyboard_flags(), 0);
    assert_eq!(screen.kitty_keyboard_stack_len(), 0);

    // CSI > flags u pushes and masks defined bits strictly to 1..=31.
    parser.put_bytes(&mut screen, b"\x1b[>3u");
    assert_eq!(screen.kitty_keyboard_raw_flags(), 3);
    assert_eq!(screen.kitty_keyboard_stack_len(), 1);

    parser.put_bytes(&mut screen, b"\x1b[>255u");
    assert_eq!(
        screen.kitty_keyboard_raw_flags(),
        crate::model::KITTY_KEYBOARD_FLAGS_MASK
    );
    assert_eq!(screen.kitty_keyboard_stack_len(), 2);

    // Omitted push param defaults to 0.
    parser.put_bytes(&mut screen, b"\x1b[>u");
    assert_eq!(screen.kitty_keyboard_raw_flags(), 0);
    assert_eq!(screen.kitty_keyboard_stack_len(), 3);

    // CSI < [n] u pops n (0 or omitted defaults to 1) and clamps cleanly to empty.
    parser.put_bytes(&mut screen, b"\x1b[<u");
    assert_eq!(
        screen.kitty_keyboard_raw_flags(),
        crate::model::KITTY_KEYBOARD_FLAGS_MASK
    );
    assert_eq!(screen.kitty_keyboard_stack_len(), 2);

    parser.put_bytes(&mut screen, b"\x1b[<0u");
    assert_eq!(screen.kitty_keyboard_raw_flags(), 3);
    assert_eq!(screen.kitty_keyboard_stack_len(), 1);

    parser.put_bytes(&mut screen, b"\x1b[<10u");
    assert_eq!(screen.kitty_keyboard_raw_flags(), 0);
    assert_eq!(screen.kitty_keyboard_stack_len(), 0);

    // CSI = flags ; mode u pushes when empty and supports modes 1, 2, 3.
    parser.put_bytes(&mut screen, b"\x1b[=5;1u");
    assert_eq!(screen.kitty_keyboard_raw_flags(), 5);
    assert_eq!(screen.kitty_keyboard_stack_len(), 1);

    parser.put_bytes(&mut screen, b"\x1b[=10;2u");
    assert_eq!(screen.kitty_keyboard_raw_flags(), 15);

    parser.put_bytes(&mut screen, b"\x1b[=6;3u");
    assert_eq!(screen.kitty_keyboard_raw_flags(), 9);

    // Omitted mode defaults to replace (1), masking out bits > 31.
    parser.put_bytes(&mut screen, b"\x1b[=65535u");
    assert_eq!(
        screen.kitty_keyboard_raw_flags(),
        crate::model::KITTY_KEYBOARD_FLAGS_MASK
    );

    // Invalid set modes leave the stack untouched.
    parser.put_bytes(&mut screen, b"\x1b[=1;0u\x1b[=1;4u\x1b[=1;99u");
    assert_eq!(
        screen.kitty_keyboard_raw_flags(),
        crate::model::KITTY_KEYBOARD_FLAGS_MASK
    );
}

#[test]
fn kitty_keyboard_query_and_input_modes_mask_to_implemented_flags() {
    let mut screen = Screen::new(4, 16);
    let mut parser = TerminalParser::default();

    parser.put_bytes(&mut screen, b"\x1b[>255u\x1b[?u");
    assert_eq!(screen.kitty_keyboard_raw_flags(), 31);
    assert_eq!(
        screen.kitty_keyboard_flags(),
        crate::model::KITTY_KEYBOARD_FLAGS_MASK
    );
    assert_eq!(
        screen.input_modes().kitty_keyboard_flags,
        crate::model::KITTY_KEYBOARD_FLAGS_MASK
    );
    assert_eq!(screen.drain_replies(), b"\x1b[?31u");
    assert_eq!(
        crate::model::IMPLEMENTED_KITTY_KEYBOARD_FLAGS,
        crate::model::KITTY_KEYBOARD_FLAGS_MASK
    );

    parser.put_bytes(&mut screen, b"\x1b[>1u\x1b[?u");
    assert_eq!(screen.drain_replies(), b"\x1b[?1u");
    parser.put_bytes(&mut screen, b"\x1b[>2u\x1b[?u");
    assert_eq!(screen.drain_replies(), b"\x1b[?2u");
    parser.put_bytes(&mut screen, b"\x1b[>31u\x1b[?u");
    assert_eq!(screen.drain_replies(), b"\x1b[?31u");

    // Malformed queries with parameters or intermediates must not emit a reply.
    parser.put_bytes(&mut screen, b"\x1b[?1u\x1b[?$u");
    assert!(screen.drain_replies().is_empty());
}

#[test]
fn kitty_keyboard_stacks_are_buffer_local_and_reset_on_ris() {
    let mut screen = Screen::new(4, 16);
    let mut parser = TerminalParser::default();

    // Primary buffer pushes 5.
    parser.put_bytes(&mut screen, b"\x1b[>5u");
    assert_eq!(screen.kitty_keyboard_raw_flags(), 5);

    // Entering alternate screen starts with an empty stack without mutating primary.
    screen.enter_alt(true);
    assert_eq!(screen.kitty_keyboard_raw_flags(), 0);
    assert_eq!(screen.kitty_keyboard_stack_len(), 0);

    parser.put_bytes(&mut screen, b"\x1b[>17u");
    assert_eq!(screen.kitty_keyboard_raw_flags(), 17);

    // Exiting alternate screen restores primary's stack intact.
    screen.exit_alt();
    assert_eq!(screen.kitty_keyboard_raw_flags(), 5);
    assert_eq!(screen.kitty_keyboard_stack_len(), 1);

    // RIS (ESC c) resets the active stack (even when invoked from alt screen).
    screen.enter_alt(true);
    parser.put_bytes(&mut screen, b"\x1b[>31u");
    assert_eq!(screen.kitty_keyboard_raw_flags(), 31);
    parser.put_bytes(&mut screen, b"\x1bc");
    assert!(!screen.is_alt());
    assert_eq!(screen.kitty_keyboard_raw_flags(), 0);
    assert_eq!(screen.kitty_keyboard_stack_len(), 0);
}

#[test]
fn kitty_keyboard_stack_is_bounded_and_ignores_malformed_csi_params() {
    let mut screen = Screen::new(4, 16);
    let mut parser = TerminalParser::default();

    let cap = crate::screen::cursor::KITTY_KEYBOARD_STACK_CAPACITY;
    for i in 0..(cap + 36) {
        let flags = (i % 31) + 1;
        parser.put_bytes(&mut screen, format!("\x1b[>{flags}u").as_bytes());
    }
    assert_eq!(screen.kitty_keyboard_stack_len(), cap);
    let expected_top = ((cap + 36 - 1) % 31) + 1;
    assert_eq!(screen.kitty_keyboard_raw_flags(), expected_top as u8);

    // Malformed sub-parameters or extra parameters must not corrupt stack state.
    parser.put_bytes(
        &mut screen,
        b"\x1b[>1;2u\x1b[>1:2u\x1b[<1;2u\x1b[<1:2u\x1b[=1;2;3u\x1b[=1:2;1u",
    );
    assert_eq!(screen.kitty_keyboard_stack_len(), cap);
    assert_eq!(screen.kitty_keyboard_raw_flags(), expected_top as u8);
}

#[test]
fn win32_input_mode_is_session_owned_queryable_and_reset_only_on_ris() {
    let mut screen = Screen::new(4, 16);
    let mut parser = TerminalParser::default();

    assert!(!screen.input_modes().win32_input_mode);
    parser.put_bytes(&mut screen, b"\x1b[?9001$p");
    assert_eq!(screen.drain_replies(), b"\x1b[?9001;2$y");

    parser.put_bytes(&mut screen, b"\x1b[?9001h\x1b[?9001$p");
    assert!(screen.input_modes().win32_input_mode);
    assert_eq!(screen.drain_replies(), b"\x1b[?9001;1$y");

    // Preserved across alternate-screen enter/exit and DECSTR (soft reset).
    screen.enter_alt(true);
    assert!(screen.is_alt());
    assert!(screen.input_modes().win32_input_mode);
    parser.put_bytes(&mut screen, b"\x1b[!p");
    assert!(screen.input_modes().win32_input_mode);
    screen.exit_alt();
    assert!(!screen.is_alt());
    assert!(screen.input_modes().win32_input_mode);

    // Explicitly disabled via ?9001l.
    parser.put_bytes(&mut screen, b"\x1b[?9001l");
    assert!(!screen.input_modes().win32_input_mode);

    // Reset by RIS (ESC c).
    parser.put_bytes(&mut screen, b"\x1b[?9001h\x1bc");
    assert!(!screen.input_modes().win32_input_mode);
}

#[test]
fn modify_other_keys_is_buffer_local_queryable_and_resets_on_decstr_and_ris() {
    let mut screen = Screen::new(4, 16);
    let mut parser = TerminalParser::default();

    assert_eq!(screen.modify_other_keys(), 0);
    parser.put_bytes(&mut screen, b"\x1b[?4m");
    assert_eq!(screen.drain_replies(), b"\x1b[>4;0m");

    parser.put_bytes(&mut screen, b"\x1b[>4;2m\x1b[?4m");
    assert_eq!(screen.modify_other_keys(), 2);
    assert_eq!(screen.input_modes().modify_other_keys, 2);
    assert_eq!(screen.drain_replies(), b"\x1b[>4;2m");

    // Out-of-range levels and unrelated resources are ignored.
    parser.put_bytes(&mut screen, b"\x1b[>4;3m\x1b[>4;99m\x1b[>1;2m\x1b[>4:2m");
    assert_eq!(screen.modify_other_keys(), 2);

    // Buffer-local isolation across alt-screen swap.
    screen.enter_alt(true);
    assert!(screen.is_alt());
    assert_eq!(screen.modify_other_keys(), 0);
    parser.put_bytes(&mut screen, b"\x1b[>4;1m\x1b[?4m");
    assert_eq!(screen.modify_other_keys(), 1);
    assert_eq!(screen.drain_replies(), b"\x1b[>4;1m");

    // DECSTR resets active buffer's modifyOtherKeys.
    parser.put_bytes(&mut screen, b"\x1b[!p");
    assert_eq!(screen.modify_other_keys(), 0);

    // Exiting alt-screen restores primary's level.
    screen.exit_alt();
    assert!(!screen.is_alt());
    assert_eq!(screen.modify_other_keys(), 2);

    // Omitted level (`CSI > 4 m`) resets to 0.
    parser.put_bytes(&mut screen, b"\x1b[>4m");
    assert_eq!(screen.modify_other_keys(), 0);

    // RIS clears modifyOtherKeys.
    parser.put_bytes(&mut screen, b"\x1b[>4;2m\x1bc");
    assert_eq!(screen.modify_other_keys(), 0);
}
