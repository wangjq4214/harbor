"""Offline unit tests for verify_extension_transport.py; mocked I/O is not ConPTY/WSL/SSH acceptance."""
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

PATH = Path(__file__).resolve().parents[1] / "terminal" / "verify_extension_transport.py"
spec = importlib.util.spec_from_file_location("extension_transport_probe", PATH)
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


class ExtensionTransportProbeTests(unittest.TestCase):
    def test_complete_csi_and_apc_boundaries(self):
        for incomplete in [b"", b"\x1b", b"\x1b[", b"\x1b[?", b"\x1b[97;5"]:
            with self.subTest(incomplete_csi=incomplete):
                self.assertFalse(probe.complete_csi(incomplete))
        for valid in [b"\x1b[?1u", b"\x1b[97;5u", b"\x1b[13;2u"]:
            with self.subTest(valid_csi=valid):
                self.assertTrue(probe.complete_csi(valid))

        for incomplete in [b"", b"\x1b_", b"\x1b_Gi=1;OK", b"\x1b_Gi=1;OK\x1b"]:
            with self.subTest(incomplete_apc=incomplete):
                self.assertFalse(probe.complete_apc(incomplete))
        self.assertTrue(probe.complete_apc(b"\x1b_Gi=1;OK\x1b\\"))

    def test_read_frame_handles_splits_and_bounds(self):
        for frame, pred in [
            (b"\x1b[?1u", probe.complete_csi),
            (b"\x1b_Gi=1;OK\x1b\\", probe.complete_apc),
        ]:
            splits = [[frame[:i], frame[i:]] for i in range(1, len(frame))]
            splits.append([bytes([b]) for b in frame])
            for chunks in splits:
                with self.subTest(frame=frame, chunks=chunks):
                    with patch.object(probe.select, "select", return_value=([7], [], [])), \
                         patch.object(probe.os, "read", side_effect=chunks):
                        self.assertEqual(probe.read_frame(7, 1.0, pred), frame)

        with patch.object(probe.select, "select", return_value=([], [], [])):
            self.assertEqual(probe.read_frame(7, 0.1, probe.complete_apc), b"")

        with patch.object(probe.select, "select", return_value=([7], [], [])), \
             patch.object(probe.os, "read", return_value=b"\x1b_G" + b"A" * 4093) as read:
            self.assertEqual(len(probe.read_frame(7, 0.1, probe.complete_apc)), 4096)
            read.assert_called_once_with(7, 4096)

    def test_read_stream_until_collects_encoded_keys_across_chunks(self):
        expected = probe.KITTY_KEYS_EXPECTED
        chunks = [expected[:4], expected[4:8], expected[8:]]
        with patch.object(probe.select, "select", return_value=([7], [], [])), \
             patch.object(probe.os, "read", side_effect=chunks):
            self.assertEqual(probe.read_stream_until(7, 1.0, expected), expected)

    def test_tmux_layer_requires_active_pane(self):
        with patch.dict(probe.os.environ, {}, clear=True):
            with self.assertRaisesRegex(RuntimeError, "active tmux pane"):
                probe.tmux_context("tmux")
        with patch.dict(probe.os.environ, {"TMUX": "sock,1,0", "TMUX_PANE": "%2"}), \
             patch.object(probe, "command_version", side_effect=["%2", "xterm-256color", "256,RGB", "tmux-256color"]):
            self.assertEqual(probe.tmux_context("tmux"), {
                "pane": "%2",
                "outer_term": "xterm-256color",
                "client_features": "256,RGB",
                "default_terminal": "tmux-256color",
            })
        self.assertIsNone(probe.tmux_context("harbor"))

    def test_infrastructure_failure_writes_report_and_marker(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "ext.json"
            with patch("sys.argv", [str(PATH), "--path", "test-only", "--output", str(output)]), \
                 patch.object(probe, "run", side_effect=RuntimeError("no tty")), \
                 patch("sys.stdout", new_callable=io.StringIO) as stdout:
                self.assertEqual(probe.main(), 1)
                self.assertIn("HARBOR_EXT_PROBE_DONE:FAIL", stdout.getvalue())
            report = json.loads(output.read_text(encoding="utf-8"))
            self.assertEqual(report["status"], "FAIL")
            self.assertEqual(report["cases"][0]["error"], "no tty")


if __name__ == "__main__":
    unittest.main()
