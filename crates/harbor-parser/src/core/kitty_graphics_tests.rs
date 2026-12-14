use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

use super::Parser;
use crate::params::Params;
use crate::perform::VtHandler;

#[derive(Default)]
struct KittyRecordingHandler {
    printed: Vec<char>,
    starts: usize,
    ends: Vec<bool>,
    payload: Vec<u8>,
    legacy_starts: Vec<u8>,
    legacy_puts: Vec<u8>,
    legacy_unhooks: Vec<bool>,
}

impl VtHandler for KittyRecordingHandler {
    fn print(&mut self, ch: char) {
        self.printed.push(ch);
    }

    fn execute(&mut self, _byte: u8) {}

    fn csi_dispatch(
        &mut self,
        _params: &Params,
        _intermediates: &[u8],
        _action: u8,
        _private_marker: Option<u8>,
    ) {
    }

    fn esc_dispatch(&mut self, _intermediates: &[u8], _byte: u8) {}

    fn osc_dispatch(&mut self, _command: &[u8], _payload: &[u8], _bell_terminated: bool) {}

    fn dcs_hook(&mut self, _params: &Params, _intermediates: &[u8], _action: u8) {}

    fn dcs_put(&mut self, byte: u8) {
        self.legacy_puts.push(byte);
    }

    fn dcs_unhook(&mut self, terminated: bool) {
        self.legacy_unhooks.push(terminated);
    }

    fn start_string(&mut self, kind: u8) {
        self.legacy_starts.push(kind);
    }

    fn kitty_graphics_start(&mut self) {
        self.starts += 1;
    }

    fn kitty_graphics_put(&mut self, byte: u8) {
        self.payload.push(byte);
    }

    fn kitty_graphics_end(&mut self, terminated: bool) {
        self.ends.push(terminated);
    }
}

fn feed_chunks(
    parser: &mut Parser,
    handler: &mut KittyRecordingHandler,
    input: &[u8],
    chunk_size: usize,
) {
    for chunk in input.chunks(chunk_size.max(1)) {
        for &byte in chunk {
            parser.advance(handler, byte);
            assert!(parser.retained_state_within_limits());
        }
    }
}

#[test]
fn streams_kitty_apc_beyond_4096_bytes_across_arbitrary_splits() {
    let body: Vec<u8> = b"a=T,f=100,m=0;"
        .iter()
        .copied()
        .chain(std::iter::repeat_n(b'A', 16_384))
        .collect();
    let mut input = Vec::with_capacity(body.len() + 7);
    input.extend_from_slice(b"\x1b_G");
    input.extend_from_slice(&body);
    input.extend_from_slice(b"\x1b\\Z");

    for chunk_size in [1, 7, 128, 4096, input.len()] {
        let mut parser = Parser::default();
        let mut handler = KittyRecordingHandler::default();
        feed_chunks(&mut parser, &mut handler, &input, chunk_size);

        assert_eq!(handler.starts, 1);
        assert_eq!(handler.ends, vec![true]);
        assert_eq!(handler.payload, body);
        assert_eq!(handler.printed, vec!['Z']);
        assert!(handler.legacy_starts.is_empty());
        assert!(handler.legacy_puts.is_empty());
        assert!(handler.legacy_unhooks.is_empty());
    }
}

#[test]
fn keeps_4096_byte_cap_for_non_kitty_strings_and_handles_empty_apc_edges() {
    for intro in [
        b"\x1b_X".as_slice(),
        b"\x1bPq".as_slice(),
        b"\x1b^".as_slice(),
        b"\x1bX".as_slice(),
    ] {
        let mut input = intro.to_vec();
        input.extend(std::iter::repeat_n(b'x', 8192));
        input.extend_from_slice(b"\x1b\\Z");

        let mut parser = Parser::default();
        let mut handler = KittyRecordingHandler::default();
        feed_chunks(&mut parser, &mut handler, &input, 13);

        assert_eq!(handler.starts, 0);
        assert!(handler.payload.is_empty());
        assert!(handler.legacy_puts.len() <= 4096);
        assert_eq!(handler.legacy_unhooks, vec![true]);
        assert_eq!(handler.printed, vec!['Z']);
    }

    for (seq, expected_terminated) in [
        (b"\x1b_\x18Z".as_slice(), false),
        (b"\x1b_\x1aZ".as_slice(), false),
        (b"\x1b_\x1b\\Z".as_slice(), true),
    ] {
        let mut parser = Parser::default();
        let mut handler = KittyRecordingHandler::default();
        feed_chunks(&mut parser, &mut handler, seq, 1);

        assert_eq!(handler.starts, 0);
        assert_eq!(handler.legacy_starts, vec![b'_']);
        assert_eq!(handler.legacy_unhooks, vec![expected_terminated]);
        assert_eq!(handler.printed, vec!['Z']);
    }
}

#[test]
fn cancels_kitty_apc_on_can_sub_and_handles_c1_mode() {
    for seq in [
        b"\x1b_Ga=T,f=32;AAAA\x18TAIL".as_slice(),
        b"\x1b_Ga=T,f=32;AAAA\x1aTAIL".as_slice(),
        b"\x1b_Ga=T,f=32;AAAA\x1b\x18TAIL".as_slice(),
        b"\x1b_Ga=T,f=32;AAAA\x1b\x1aTAIL".as_slice(),
    ] {
        let mut parser = Parser::default();
        let mut handler = KittyRecordingHandler::default();
        feed_chunks(&mut parser, &mut handler, seq, 3);

        assert_eq!(handler.starts, 1);
        assert_eq!(handler.ends, vec![false]);
        assert_eq!(handler.printed, vec!['T', 'A', 'I', 'L']);
    }

    let c1_seq = [0x9f, b'G', b'a', b'=', b'q', 0x9c, b'O', b'K'];
    let mut enabled = Parser::default();
    enabled.set_c1_enabled(true);
    let mut enabled_handler = KittyRecordingHandler::default();
    feed_chunks(&mut enabled, &mut enabled_handler, &c1_seq, 2);
    assert_eq!(enabled_handler.starts, 1);
    assert_eq!(enabled_handler.ends, vec![true]);
    assert_eq!(enabled_handler.payload, b"a=q");
    assert_eq!(enabled_handler.printed, vec!['O', 'K']);

    let mut disabled = Parser::default();
    disabled.set_c1_enabled(false);
    let mut disabled_handler = KittyRecordingHandler::default();
    feed_chunks(&mut disabled, &mut disabled_handler, &c1_seq, 2);
    assert_eq!(disabled_handler.starts, 0);
    assert!(disabled_handler.ends.is_empty());
}

proptest! {
    #![proptest_config(Config {
        cases: 128,
        rng_seed: RngSeed::Fixed(0x004b_6974_7479_0001),
        ..Config::default()
    })]

    #[test]
    fn streaming_kitty_apc_never_leaks_text_and_recovers_after_terminator(
        payload in prop::collection::vec(0x20u8..=0x7e, 0..=16_384),
        ending in 0u8..3,
        chunk_size in 1usize..=257,
    ) {
        let mut input = b"\x1b_G".to_vec();
        input.extend_from_slice(&payload);
        match ending {
            0 => input.extend_from_slice(b"\x1b\\"),
            1 => input.push(0x18),
            _ => input.push(0x1a),
        }
        input.push(b'Z');

        let mut parser = Parser::default();
        let mut handler = KittyRecordingHandler::default();
        feed_chunks(&mut parser, &mut handler, &input, chunk_size);

        prop_assert_eq!(handler.starts, 1);
        prop_assert_eq!(handler.ends, vec![ending == 0]);
        prop_assert_eq!(handler.payload, payload);
        prop_assert_eq!(handler.printed, vec!['Z']);
    }
}
