use std::io::Write;

use flate2::Compression as FlateCompression;
use flate2::write::ZlibEncoder;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

use super::decoder::*;
use crate::parser::TerminalParser;
use crate::screen::Screen;

fn encode_base64(input: &[u8]) -> Vec<u8> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(b0 >> 2) as usize]);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize]);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize]);
        } else {
            out.push(b'=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize]);
        } else {
            out.push(b'=');
        }
    }
    out
}

fn zlib_compress(input: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), FlateCompression::fast());
    encoder.write_all(input).unwrap();
    encoder.finish().unwrap()
}

fn encode_png_rgba(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(pixels).unwrap();
    drop(writer);
    out
}

fn encode_png_rgb(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(pixels).unwrap();
    drop(writer);
    out
}

fn encode_png_grayscale(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(pixels).unwrap();
    drop(writer);
    out
}

fn encode_png_indexed(width: u32, height: u32, palette: &[u8], indices: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_palette(palette);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(indices).unwrap();
    drop(writer);
    out
}

fn feed_frame(
    decoder: &mut KittyGraphicsDecoder,
    body: &[u8],
    terminated: bool,
) -> Option<GraphicsAction> {
    decoder.start();
    for &b in body {
        decoder.put(b);
    }
    decoder.finish(terminated)
}

fn screen_text(screen: &Screen) -> String {
    let mut out = String::new();
    for r in 0..screen.rows() {
        for c in 0..screen.cols() {
            out.push_str(&screen.cell(r, c).raw_text());
        }
    }
    out
}

#[test]
fn decodes_query_transmit_display_place_and_delete_actions() {
    let mut decoder = KittyGraphicsDecoder::default();

    let query = feed_frame(&mut decoder, b"a=q,i=31,s=1,v=1,f=24,t=d;AAAA", true);
    assert_eq!(
        query,
        Some(GraphicsAction::Query {
            id: Some(31),
            image_number: None,
            quiet: QuietMode::Normal,
        })
    );

    let rgba_b64 = encode_base64(&[10, 20, 30, 40, 50, 60, 70, 80]);
    let mut tx_frame = b"i=7,I=9,s=2,v=1,f=32;".to_vec();
    tx_frame.extend_from_slice(&rgba_b64);
    assert_eq!(
        feed_frame(&mut decoder, &tx_frame, true),
        Some(GraphicsAction::Transmit {
            image: DecodedImage {
                width: 2,
                height: 1,
                rgba: vec![10, 20, 30, 40, 50, 60, 70, 80],
            },
            id: Some(7),
            image_number: Some(9),
            quiet: QuietMode::Normal,
            display: None,
        })
    );

    let rgb_b64 = encode_base64(&[1, 2, 3, 4, 5, 6]);
    let mut tx_disp = b"a=T,i=8,f=24,s=2,v=1,c=4,r=2,z=-5,C=1;".to_vec();
    tx_disp.extend_from_slice(&rgb_b64);
    assert_eq!(
        feed_frame(&mut decoder, &tx_disp, true),
        Some(GraphicsAction::Transmit {
            image: DecodedImage {
                width: 2,
                height: 1,
                rgba: vec![1, 2, 3, 255, 4, 5, 6, 255],
            },
            id: Some(8),
            image_number: None,
            quiet: QuietMode::Normal,
            display: Some(PlacementSpec {
                cols: Some(4),
                rows: Some(2),
                z_index: -5,
                cursor_movement: CursorMovement::Stay,
                ..PlacementSpec::default()
            }),
        })
    );

    assert_eq!(
        feed_frame(
            &mut decoder,
            b"a=p,i=8,p=3,x=1,y=2,w=10,h=20,X=3,Y=4,c=5,r=6,z=2",
            true
        ),
        Some(GraphicsAction::Place {
            id: Some(8),
            image_number: None,
            placement: PlacementSpec {
                placement_id: Some(3),
                src_x: 1,
                src_y: 2,
                src_width: 10,
                src_height: 20,
                cell_x_offset: 3,
                cell_y_offset: 4,
                cols: Some(5),
                rows: Some(6),
                z_index: 2,
                cursor_movement: CursorMovement::Move,
            },
            quiet: QuietMode::Normal,
        })
    );
}

#[test]
fn decodes_all_delete_selectors_and_free_data_flag() {
    let mut decoder = KittyGraphicsDecoder::default();
    let cases = [
        (b"a=d".as_slice(), DeleteSelector::All, false),
        (b"a=d,d=a".as_slice(), DeleteSelector::All, false),
        (b"a=d,d=A".as_slice(), DeleteSelector::All, true),
        (
            b"a=d,d=i,i=12,p=4".as_slice(),
            DeleteSelector::ById {
                id: 12,
                placement_id: Some(4),
            },
            false,
        ),
        (
            b"a=d,d=I,i=12".as_slice(),
            DeleteSelector::ById {
                id: 12,
                placement_id: None,
            },
            true,
        ),
        (
            b"a=d,d=n,I=77,p=1".as_slice(),
            DeleteSelector::ByNumber {
                image_number: 77,
                placement_id: Some(1),
            },
            false,
        ),
        (
            b"a=d,d=N,I=77".as_slice(),
            DeleteSelector::ByNumber {
                image_number: 77,
                placement_id: None,
            },
            true,
        ),
        (
            b"a=d,d=p,x=3,y=4".as_slice(),
            DeleteSelector::AtPosition { x: 3, y: 4 },
            false,
        ),
        (
            b"a=d,d=P,x=3,y=4".as_slice(),
            DeleteSelector::AtPosition { x: 3, y: 4 },
            true,
        ),
        (b"a=d,d=c".as_slice(), DeleteSelector::AtCursor, false),
        (b"a=d,d=C".as_slice(), DeleteSelector::AtCursor, true),
        (
            b"a=d,d=x,x=9".as_slice(),
            DeleteSelector::AtColumn { x: 9 },
            false,
        ),
        (
            b"a=d,d=X,x=9".as_slice(),
            DeleteSelector::AtColumn { x: 9 },
            true,
        ),
        (
            b"a=d,d=y,y=5".as_slice(),
            DeleteSelector::AtRow { y: 5 },
            false,
        ),
        (
            b"a=d,d=Y,y=5".as_slice(),
            DeleteSelector::AtRow { y: 5 },
            true,
        ),
        (
            b"a=d,d=z,z=-3".as_slice(),
            DeleteSelector::AtZIndex { z: -3 },
            false,
        ),
        (
            b"a=d,d=Z,z=7".as_slice(),
            DeleteSelector::AtZIndex { z: 7 },
            true,
        ),
        (
            b"a=d,d=r,x=2,y=10".as_slice(),
            DeleteSelector::ByIdRange {
                min_id: 2,
                max_id: 10,
            },
            false,
        ),
        (
            b"a=d,d=R,x=2,y=10".as_slice(),
            DeleteSelector::ByIdRange {
                min_id: 2,
                max_id: 10,
            },
            true,
        ),
    ];

    for (frame, selector, free_data) in cases {
        assert_eq!(
            feed_frame(&mut decoder, frame, true),
            Some(GraphicsAction::Delete {
                selector,
                free_data,
                quiet: QuietMode::Normal,
            }),
            "failed for {:?}",
            String::from_utf8_lossy(frame)
        );
    }
}

#[test]
fn decodes_png_variants_zlib_compression_and_multichunk_transfers() {
    let mut decoder = KittyGraphicsDecoder::default();

    // PNG RGBA, RGB, Grayscale, Indexed
    let png_rgba = encode_png_rgba(2, 1, &[10, 20, 30, 40, 50, 60, 70, 80]);
    let png_rgb = encode_png_rgb(2, 1, &[1, 2, 3, 4, 5, 6]);
    let png_gray = encode_png_grayscale(2, 1, &[128, 255]);
    let png_idx = encode_png_indexed(2, 1, &[9, 8, 7, 100, 110, 120], &[0, 1]);

    for (png_bytes, expected_rgba) in [
        (png_rgba.as_slice(), vec![10, 20, 30, 40, 50, 60, 70, 80]),
        (png_rgb.as_slice(), vec![1, 2, 3, 255, 4, 5, 6, 255]),
        (
            png_gray.as_slice(),
            vec![128, 128, 128, 255, 255, 255, 255, 255],
        ),
        (png_idx.as_slice(), vec![9, 8, 7, 255, 100, 110, 120, 255]),
    ] {
        let mut frame = b"a=t,f=100;".to_vec();
        frame.extend_from_slice(&encode_base64(png_bytes));
        assert_eq!(
            feed_frame(&mut decoder, &frame, true),
            Some(GraphicsAction::Transmit {
                image: DecodedImage {
                    width: 2,
                    height: 1,
                    rgba: expected_rgba,
                },
                id: None,
                image_number: None,
                quiet: QuietMode::Normal,
                display: None,
            })
        );
    }

    // Zlib-compressed >4096-byte multi-chunk RGBA transfer
    let raw_rgba: Vec<u8> = (0..(64 * 64 * 4)).map(|i| (i % 251) as u8).collect();
    let compressed = zlib_compress(&raw_rgba);
    let b64 = encode_base64(&compressed);
    // Split into multiple chunks (including >4096 bytes if uncompressed)
    let split1 = b64.len() / 3;
    let split2 = (b64.len() * 2) / 3;

    let mut c1 = b"a=T,i=42,f=32,o=z,s=64,v=64,m=1;".to_vec();
    c1.extend_from_slice(&b64[..split1]);
    assert_eq!(feed_frame(&mut decoder, &c1, true), None);

    let mut c2 = b"m=1;".to_vec();
    c2.extend_from_slice(&b64[split1..split2]);
    assert_eq!(feed_frame(&mut decoder, &c2, true), None);

    let mut c3 = b"m=0;".to_vec();
    c3.extend_from_slice(&b64[split2..]);
    assert_eq!(
        feed_frame(&mut decoder, &c3, true),
        Some(GraphicsAction::Transmit {
            image: DecodedImage {
                width: 64,
                height: 64,
                rgba: raw_rgba,
            },
            id: Some(42),
            image_number: None,
            quiet: QuietMode::Normal,
            display: Some(PlacementSpec::default()),
        })
    );
}

#[test]
fn rejects_unsupported_transfer_media_and_honors_quiet_modes() {
    let dir = tempfile::tempdir().unwrap();
    let probe_path = dir.path().join("do-not-open.png");
    let path_b64 = encode_base64(probe_path.to_string_lossy().as_bytes());

    for medium in *b"fts" {
        for (quiet_flag, expect_reply) in [(0, true), (1, true), (2, false)] {
            let mut decoder = KittyGraphicsDecoder::default();
            let mut frame = format!("a=t,i=5,t={},q={quiet_flag};", medium as char).into_bytes();
            frame.extend_from_slice(&path_b64);
            let res = feed_frame(&mut decoder, &frame, true);
            if expect_reply {
                let Some(GraphicsAction::Reply(reply)) = res else {
                    panic!(
                        "expected ENOTSUP reply for t={} q={quiet_flag}",
                        medium as char
                    );
                };
                let text = String::from_utf8(reply).unwrap();
                assert!(
                    text.starts_with("\x1b_Gi=5;ENOTSUP:"),
                    "unexpected reply: {text}"
                );
                assert!(text.ends_with("\x1b\\"));
            } else {
                assert_eq!(res, None);
            }
        }
    }
    assert!(!probe_path.exists());

    // Quiet mode checks on TerminalParser query OK replies
    for (q, expected_reply) in [
        (0, b"\x1b_Gi=9;OK\x1b\\".as_slice()),
        (1, b"".as_slice()),
        (2, b"".as_slice()),
    ] {
        let mut screen = Screen::new(4, 20);
        let mut parser = TerminalParser::default();
        let seq = format!("\x1b_Ga=q,i=9,q={q};AAAA\x1b\\");
        parser.put_bytes(&mut screen, seq.as_bytes());
        assert_eq!(screen.drain_replies(), expected_reply);
        assert_eq!(screen_text(&screen), " ".repeat(80));
    }
}

#[test]
fn enforces_hard_payload_dimension_and_zlib_limits_without_leaking_text() {
    let mut decoder = KittyGraphicsDecoder::default();

    // 1. Control header > 4096 bytes
    let mut huge_header = b"a=q,i=1,".to_vec();
    huge_header.extend(std::iter::repeat_n(b'x', 4100));
    let Some(GraphicsAction::Reply(r)) = feed_frame(&mut decoder, &huge_header, true) else {
        panic!("expected header overflow error");
    };
    assert!(String::from_utf8_lossy(&r).contains("EFBIG"));

    // 2. Encoded payload > 16 MiB across chunks (subsequent chunks swallowed cleanly)
    decoder.start();
    for &b in b"a=t,i=11,f=32,s=1,v=1,m=1;" {
        decoder.put(b);
    }
    for _ in 0..(MAX_ENCODED_PAYLOAD_BYTES + 16) {
        decoder.put(b'A');
    }
    let Some(GraphicsAction::Reply(r)) = decoder.finish(true) else {
        panic!("expected EFBIG on encoded > 16 MiB");
    };
    assert!(String::from_utf8_lossy(&r).contains("EFBIG"));
    assert_eq!(feed_frame(&mut decoder, b"m=0;AAAA", true), None);

    // 3. Decoded dimensions > 4096x4096 or decoded RGBA > 16 MiB (e.g. 2049x2049)
    let Some(GraphicsAction::Reply(r)) =
        feed_frame(&mut decoder, b"a=t,i=12,f=32,s=4097,v=1;AAAA", true)
    else {
        panic!("expected EFBIG on width > 4096");
    };
    assert!(String::from_utf8_lossy(&r).contains("EFBIG"));

    let Some(GraphicsAction::Reply(r)) =
        feed_frame(&mut decoder, b"a=t,i=13,f=32,s=2049,v=2049;AAAA", true)
    else {
        panic!("expected EFBIG on >16 MiB decoded RGBA");
    };
    assert!(String::from_utf8_lossy(&r).contains("EFBIG"));

    // 4. PNG header claiming 4096x4096 (64 MiB RGBA) rejected before allocating 64 MiB
    // Build minimal valid PNG IHDR for 4096x4096 RGBA8 + empty IDAT.
    let mut big_ihdr_png = Vec::new();
    big_ihdr_png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let ihdr_data = [
        0x00, 0x00, 0x10, 0x00, // width = 4096
        0x00, 0x00, 0x10, 0x00, // height = 4096
        8, 6, 0, 0, 0, // 8-bit RGBA
    ];
    let crc = crc32(b"IHDR", &ihdr_data);
    big_ihdr_png.extend_from_slice(&13u32.to_be_bytes());
    big_ihdr_png.extend_from_slice(b"IHDR");
    big_ihdr_png.extend_from_slice(&ihdr_data);
    big_ihdr_png.extend_from_slice(&crc.to_be_bytes());
    let idat_crc = crc32(b"IDAT", &[]);
    big_ihdr_png.extend_from_slice(&0u32.to_be_bytes());
    big_ihdr_png.extend_from_slice(b"IDAT");
    big_ihdr_png.extend_from_slice(&idat_crc.to_be_bytes());
    let mut big_png_frame = b"a=t,i=14,f=100;".to_vec();
    big_png_frame.extend_from_slice(&encode_base64(&big_ihdr_png));
    let Some(GraphicsAction::Reply(r)) = feed_frame(&mut decoder, &big_png_frame, true) else {
        panic!("expected EFBIG on 4096x4096 PNG header");
    };
    assert!(String::from_utf8_lossy(&r).contains("EFBIG"));

    // 5. Zlib bomb (>16 MiB decompressed from zeros)
    let zeros = vec![0u8; MAX_DECODED_RGBA_BYTES + 4096];
    let bomb = zlib_compress(&zeros);
    let mut bomb_frame = b"a=t,i=15,f=32,o=z,s=2048,v=2048;".to_vec();
    bomb_frame.extend_from_slice(&encode_base64(&bomb));
    let Some(GraphicsAction::Reply(r)) = feed_frame(&mut decoder, &bomb_frame, true) else {
        panic!("expected EFBIG on zlib bomb");
    };
    assert!(String::from_utf8_lossy(&r).contains("EFBIG"));

    // 6. Corrupt zlib / PNG / base64 / malformed header
    for bad in [
        b"a=t,i=16,f=32,o=z,s=1,v=1;AAAA".as_slice(),
        b"a=t,i=17,f=100;AAAA".as_slice(),
        b"a=t,i=18,f=32,s=1,v=1;!!!".as_slice(),
        b"a=t,bad_segment,i=19;AAAA".as_slice(),
    ] {
        let Some(GraphicsAction::Reply(r)) = feed_frame(&mut decoder, bad, true) else {
            panic!(
                "expected error reply for {:?}",
                String::from_utf8_lossy(bad)
            );
        };
        assert!(String::from_utf8_lossy(&r).contains("EINVAL"));
    }
}

#[test]
fn terminal_parser_reassembles_fragmented_reads_and_cancels_cleanly_on_can_sub_ris() {
    let mut screen = Screen::new(4, 20);
    let mut parser = TerminalParser::default();

    // Multi-chunk > 4096 B PNG query/transmit interleaved with fragmented reads, CAN, and RIS
    let mut state = 0x1234_5678u32;
    let mut pixels = Vec::with_capacity(64 * 64 * 4);
    for _ in 0..(64 * 64 * 4) {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        pixels.push(state as u8);
    }
    let png = encode_png_rgba(64, 64, &pixels);
    let b64 = encode_base64(&png);
    assert!(b64.len() > 4096);

    let mut stream = Vec::new();
    stream.extend_from_slice(b"\x1b_Ga=q,i=1;AAAA\x1b\\");
    // Interrupted chunked transfer via CAN
    stream.extend_from_slice(b"\x1b_Ga=t,i=2,f=32,s=1,v=1,m=1;AA\x1b\\");
    stream.extend_from_slice(b"\x1b_Gm=0;AA\x18");
    // Fragmented > 4096 B frame
    stream.extend_from_slice(b"\x1b_Ga=T,i=3,f=100;");
    stream.extend_from_slice(&b64);
    stream.extend_from_slice(b"\x1b\\");
    // Trailing text after protocol frames
    stream.extend_from_slice(b"VISIBLE");

    for chunk in stream.chunks(17) {
        parser.put_bytes(&mut screen, chunk);
    }

    assert_eq!(screen.drain_replies(), b"\x1b_Gi=1;OK\x1b\\");
    let text = screen_text(&screen);
    assert!(text.starts_with("VISIBLE"));
    assert_eq!(text[7..].trim(), "");

    // RIS clears in-flight chunked state
    parser.put_bytes(&mut screen, b"\x1b_Ga=t,i=4,f=32,s=1,v=1,m=1;AAAA\x1b\\");
    parser.put_bytes(&mut screen, b"\x1bc");
    parser.put_bytes(&mut screen, b"\x1b_Gm=0;AAAA\x1b\\");
    // Subsequent m=0 without prior chunk treats it as standalone empty-image EINVAL, not merged with i=4
    let reply = String::from_utf8(screen.drain_replies()).unwrap();
    assert!(!reply.contains("i=4"));
}

fn crc32(tag: &[u8], data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in tag.iter().chain(data.iter()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

proptest! {
    #![proptest_config(Config {
        cases: 64,
        rng_seed: RngSeed::Fixed(0x004b_6974_7479_0002),
        ..Config::default()
    })]

    #[test]
    fn malformed_kitty_apc_frames_never_leak_bytes_into_screen_cells(
        body in prop::collection::vec(0x20u8..=0x7e, 0..=8192),
        ending in 0u8..3,
        chunk_size in 1usize..=128,
    ) {
        let mut seq = b"\x1b_G".to_vec();
        seq.extend_from_slice(&body);
        match ending {
            0 => seq.extend_from_slice(b"\x1b\\"),
            1 => seq.push(0x18),
            _ => seq.push(0x1a),
        }
        seq.extend_from_slice(b"OK");

        let mut screen = Screen::new(2, 10);
        let mut parser = TerminalParser::default();
        for chunk in seq.chunks(chunk_size) {
            parser.put_bytes(&mut screen, chunk);
        }

        let text = screen_text(&screen);
        prop_assert!(text.starts_with("OK"));
        prop_assert_eq!(text[2..].trim(), "");
    }
}
