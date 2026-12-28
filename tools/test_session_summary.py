#!/usr/bin/env python3
"""Synthetic only. No session or player data is used as a fixture."""
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from contextlib import redirect_stdout, redirect_stderr
from unittest.mock import patch

import session_summary as stats


def line(msg, target="noita_proxy::net", level="INFO"):
    return f"2026-12-27T18:59:54.095912Z {level:>5} {target}: {msg}\n"


def load(level, age, size=48):
    return line(f"Adaptive sync pressure {level}, {size} bytes, oldest {age}, "
                "unsent 45 bytes for 3.125ms, 1 retries, 2 merged, 0 skin deferrals",
                target="noita_proxy::net::driver")


def link(rtt, state="ok"):
    return line(f"link role=guest transport=steam target=host rtt_us={rtt} quality_local=0.950 "
                f"quality_remote=- lost=- sent=- bytes=178 unsent=120 age_ms=200 "
                f"silence_ms=770 retries=0 state={state}", target="foxy_link")


def motion(slot=0, fps=60, fps_age=10, age=0, hz=60, gap=17, moving=1, dc=0, window=5000, shots=None):
    tail = "" if shots is None else " casts={} projectiles={} peak_projectiles={}".format(*shots)
    return line(f"slot={slot} fps={fps} fps_age_ms={fps_age} position_age_ms={age} "
                f"positions_hz={hz} max_gap_ms={gap} moving={moving} dc={dc} sample_ms={window}{tail}",
                target="foxy_motion")


class SummaryTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)

    def test_peer_backlog_is_separate_from_adaptive_pressure(self):
        report=stats.summarize([
            load(3, "8.2s", 132408),
            line("Backlog for 12345678901234567, 248241 bytes, oldest 21.562516497s, merged 797 packets",
                 "noita_proxy::net::session", "WARN")])
        self.assertEqual(report["observed_max"]["queue_bytes"],132408)
        self.assertEqual(report["observed_max"]["peer_queue_bytes"],248241)
        self.assertEqual(report["observed_max"]["peer_queue_oldest_ms"],21562.516)
        self.assertNotIn("12345678901234567",json.dumps(report))
        self.assertIn("21562.516",stats.render(1,report))

    def test_silence_age_and_pressure_are_not_rtt(self):
        report = stats.summarize([
            line("Is host: false"), line("New stream connected"), line("Settings sent"),
            load(1, "982.396201ms"), load(0, "35.793µs"), load(1, "425ns"),
            load(3, "12.4s", 65536), load(2, "283.5us"),
            line("Steam membership disconnected, retrying the original lobby", level="WARN"),
            line("Verified membership of the original Steam lobby"),
            line("Verified stream resumed with 90000"),
            line("Microphone callback failed: buffer size changed to: 256", level="WARN")])
        self.assertEqual(report["events"], dict(guest_starts=1, game_bridges=1, settings_sent=1,
            pressure_1=2, pressure_0=1, pressure_3=1, pressure_2=1, warn=2, microphone_warnings=1,
            lobby_lost=1, lobby_recovered=1, stream_resumed=1))
        self.assertEqual(report["observed_max"],
                         dict(queue_bytes=65536, queue_oldest_ms=12400, queue_unsent_bytes=45))
        self.assertEqual(report["rtt_samples"], 0)
        self.assertIsNone(report["rtt_ms_p95"])

    def test_real_transport_measurements_only_and_nearest_rank(self):
        report = stats.summarize([link(1000 * n) for n in range(1, 20)] + [
            link("-", "recovering"), link("-3"), link("NaN"), link("0.3"),
            link(30000), line("quic peer=19 rtt_us=3000000 lost=8 sent=23", "foxy_link", "DEBUG")])
        self.assertEqual(report["rtt_samples"], 20)
        self.assertEqual(report["rtt_ms_p50"], 10)
        self.assertEqual(report["rtt_ms_p95"], 19)
        self.assertEqual(report["quality_min"], {"quality_local": .95})
        self.assertEqual(report["events"]["recovering_samples"], 1)
        self.assertEqual(report["observed_max"]["link_silence_ms"], 770)
        self.assertNotIn("queue_oldest_ms", report["observed_max"])

    def test_counter_peaks_are_not_summed_across_periodic_records(self):
        debug = line("quic peer=19 rtt_us=21000 lost=8 sent=23", "foxy_link", "DEBUG")
        self.assertEqual(stats.summarize([debug])["rtt_ms_p50"], 21)
        quic = line("link role=host transport=quic target=guest2 rtt_us=32000 "
                    "lost=4 sent=200 state=busy", "foxy_link")
        report = stats.summarize([debug, quic, quic])
        self.assertEqual(report["rtt_samples"], 2)
        self.assertEqual(report["rtt_ms_p50"], 32)
        self.assertEqual(report["observed_max"]["link_lost"], 4)
        self.assertEqual(report["observed_max"]["link_sent"], 200)
        self.assertEqual(report["events"]["busy_samples"], 2)

    def test_text_and_json_do_not_echo_names_paths_ids_or_untrusted_messages(self):
        fake = self.root / "private-path"
        fake.write_text(line("Chosen nickname: SecretName ERROR NoConnection") +
                        line("Peer 99351121 connected via 203.0.113.8:5167") +
                        line("EW integrity peer 99351121: verified") +
                        line("EW integrity peer 37712345: mismatch") +
                        line("LimitExceeded at 203.0.113.8 for SecretName", level="WARN") +
                        line("link role=guest transport=private-path rtt_us=777", "foxy_link"))
        for options in ([], ["--json"]):
            out = io.StringIO()
            args = ["cli", *options, str(fake), str(fake.parent / "missing-file")]
            with patch("sys.argv", args), redirect_stdout(out), redirect_stderr(out):
                self.assertEqual(stats.main(), 0)
            for private in ["private-path", "SecretName", "99351121", "37712345", "203.0.113.8",
                            "18:59", "missing-file", "Traceback"]:
                self.assertNotIn(private, out.getvalue())
            if options:
                report, missing = json.loads(out.getvalue())
                self.assertEqual(report["events"], dict(integrity_verified=1, integrity_mismatch=1,
                                                         warn=1, LimitExceeded=1))
                self.assertEqual(missing, {"unavailable": True})

    def test_motion_freshness_drops_stale_and_offline_without_touching_link_rtt(self):
        report = stats.summarize([
            line("New stream connected"), motion(), motion(1, 60), motion(1, 50, 5000),
            motion(1, 40, 350), motion(1, 30, 0), motion(1, 2, 5001), motion(1, 1, -1),
            motion(1, -1, -1), motion(1, 0, 0, age=90000, gap=90000, dc=1),
            line("link role=host transport=steam target=guest1 slot=1 fps=1 rtt_us=154000", "foxy_link")])
        self.assertEqual(report["rtt_ms_p50"], 154)
        own, remote = report["motion"]
        self.assertEqual((own["slot"], own["fps_samples"], own["fps_min"]), (0, 1, 60))
        self.assertEqual((remote["slot"], remote["fps_samples"], remote["samples"]), (1, 4, 8))
        self.assertEqual((remote["fps_min"], remote["fps_p50"]), (30, 40))
        self.assertEqual((remote["fps_below_50"], remote["fps_at_most_30"]), (2, 1))
        self.assertEqual((remote["disconnected_samples"], remote["stale_fps_samples"]), (1, 1))
        self.assertEqual(remote["missing_fps_samples"], 2)
        self.assertEqual((remote["max_gap_ms"], remote["max_position_age_ms"]), (17, 0))
        rendered = stats.render(1, report)
        self.assertIn("FPS p50 / минимум 40 / 30", rendered)
        self.assertIn("#1", rendered)
        self.assertNotIn("guest1", rendered)

    def test_motion_missing_positions_and_idle_samples_are_different(self):
        report = stats.summarize([
            motion(2, 50, age=4, hz=51, gap=50, moving=0),
            motion(2, 41, age=12000, hz=0, gap=12000, moving=-1),
            motion(2, 0, age=130, hz=0, gap=13000, moving=1),
            motion(3, -1, -1, age=-1, hz=-1, gap=-1, moving=-1)])
        peer, missing = report["motion"]
        self.assertEqual(peer["no_pose_windows"], 1)
        self.assertEqual(peer["static_windows"], 1)
        self.assertEqual((peer["max_gap_ms"], peer["max_position_age_ms"]), (13000, 12000))
        self.assertEqual((peer["positions_hz_p50"], peer["fps_min"]), (0, 0))
        self.assertEqual((missing["fps_samples"], missing["no_pose_windows"]), (0, 0))
        for key in ("fps_min", "fps_p50", "max_gap_ms", "max_position_age_ms", "positions_hz_p50"):
            self.assertIsNone(missing[key])
        self.assertEqual(report["rtt_samples"], 0)

    def test_shots_use_only_measured_intervals_and_keep_slots_and_bridges_separate(self):
        report = stats.summarize([
            motion(window=30000), motion(shots=(5, 25, 7)), motion(window=10000, shots=(1, 5, 4)),
            motion(shots=(0, 0, 0)), motion(1, fps_age=9000, shots=(8, 24, 11)),
            motion(1, dc=1, shots=(0, 3, 3)), line("New stream connected"), motion(1)])
        own, remote, legacy = report["motion"]
        self.assertEqual((own["shot_samples"], own["samples"], own["shot_window_ms"]), (3, 4, 20000))
        self.assertEqual((own["casts"], own["projectiles"], own["peak_projectiles"]), (6, 30, 7))
        self.assertEqual((own["casts_per_second"], own["projectiles_per_second"]), (0.3, 1.5))
        self.assertEqual((remote["slot"], remote["fps_samples"], remote["disconnected_samples"]), (1, 0, 1))
        self.assertEqual((remote["casts"], remote["projectiles"], remote["peak_projectiles"]), (8, 27, 11))
        self.assertEqual((legacy["bridge"], legacy["slot"]), (2, 1))
        self.assertNotIn("shot_samples", legacy)
        rendered = stats.render(1, report)
        self.assertEqual(rendered.count("выстрелов палочкой"), 2)
        self.assertIn("За 20 с (3/4 интервалов)", rendered)
        self.assertIn("снарядов — 30 (1.5/с), максимум за кадр — 7", rendered)

    def test_old_log_has_no_shot_metrics_and_measured_zero_is_explicit_in_cli(self):
        old = stats.summarize([motion(), motion(1)])
        self.assertNotIn("снаряд", stats.render(1, old))
        for field in ("casts", "projectiles", "shot_samples", "shot_window_ms"):
            self.assertNotIn(field, json.dumps(old))
        path = self.root / "proxy.log"
        path.write_text(motion(shots=(0, 0, 0)) + motion(1, shots=(9999999, 9999999, 9999999)))
        for options in ([], ["--json"]):
            output = io.StringIO()
            with patch("sys.argv", ["cli", *options, str(path)]), redirect_stdout(output):
                self.assertEqual(stats.main(), 0)
            if options:
                own, remote = json.loads(output.getvalue())[0]["motion"]
                self.assertEqual((own["casts"], own["projectiles"], own["peak_projectiles"]), (0, 0, 0))
                self.assertEqual((remote["casts"], remote["projectiles"], remote["peak_projectiles"]),
                                 (9999999, 9999999, 9999999))
            else:
                self.assertIn("выстрелов палочкой — 0 (0/с)", output.getvalue())
                self.assertIn("максимум за кадр — 9999999", output.getvalue())

    def test_malformed_shot_suffix_rejects_the_whole_row(self):
        base = motion().rstrip()
        invalid = [base + tail for tail in (
            " casts=1", " casts=1 projectiles=2", " projectiles=2 peak_projectiles=1",
            " casts=1 peak_projectiles=1 projectiles=2", " casts=1 projectiles=2 peak_projectiles=1 id=secret",
            " casts=1 projectiles=2 peak_projectiles=1 casts=1")]
        for index in range(3):
            for bad in ("", "secret", "-1", "+1", "1.5", "10000000", "１２"):
                fields = [1, 2, 1]
                fields[index] = bad
                invalid.append(motion(shots=fields))
        invalid.extend([motion(window=0, shots=(1, 2, 1)), motion(shots=(1, 2, 1)).replace("INFO", "DEBUG")])
        report = stats.summarize(invalid)
        self.assertEqual(report["motion"], [])
        self.assertNotIn("secret", json.dumps(report) + stats.render(1, report))

    def test_reused_slots_and_applied_settings(self):
        first = line("Applied Noita rules mode=LocalAlternate dont_run=false share_gold=false")
        second = line("Applied Noita rules mode=LocalHeartOnly dont_run=true share_gold=true")
        report = stats.summarize([first, motion(1, 40), line("New stream connected"), second, motion(1, 60)])
        self.assertEqual([(r["bridge"], r["slot"], r["fps_min"]) for r in report["motion"]],
                         [(1, 1, 40), (2, 1, 60)])
        self.assertEqual(report["rules"], dict(mode="LocalHeartOnly", dont_run=True, share_gold=True))
        rendered = stats.render(1, report)
        self.assertIn("только сердце", rendered)
        self.assertIn("стоит на месте", rendered)
        self.assertIn("общий доход и личные траты", rendered)
        self.assertIsNone(stats.summarize([second, line("New stream connected")])["rules"])
        for mode in ("LocalAlternate", "LocalNormal", "LocalHeartOnly", "LocalPermadeath", "PvP", "Shared"):
            parsed = stats.summarize([first.replace("LocalAlternate", mode)])
            self.assertEqual(parsed["rules"]["mode"], mode)
            self.assertEqual("может убегать" in stats.render(1, parsed), mode in ("LocalAlternate", "LocalHeartOnly"))

    def test_motion_admits_only_rust_numeric_rows_and_applied_rules(self):
        invalid = [motion(slot=-1), motion(slot=65536), motion(fps=1001), motion(fps_age=3600001),
                   motion(age=-3), motion(hz=10001), motion(gap=3600001), motion(moving=2),
                   motion(dc=3), motion(window=0), motion(slot="secret"), motion(slot=12345678),
                   motion().replace("INFO", "DEBUG"), motion().replace("foxy_motion", "foxy_link"),
                   motion().strip() + " id=12345678", line("Applied Noita rules mode=secret dont_run=true share_gold=true"),
                   line("Applied Noita rules mode=Shared dont_run=true share_gold=true", "other"),
                   line("Applied Noita rules mode=PvP dont_run=false share_gold=true", level="DEBUG")]
        report = stats.summarize(invalid)
        self.assertIsNone(report["rules"])
        self.assertEqual(report["motion"], [])
        for output in (json.dumps(report), stats.render(1, report)):
            self.assertNotIn("12345678", output)
            self.assertNotIn("secret", output)

    def test_partial_tail_and_invalid_utf8_do_not_forge_complete_entries(self):
        path = self.root / "proxy.log"
        complete = line("Is host: true").encode()
        before = b"A" * (stats.LINE_BYTES + 50) + b"\xff\n"
        after = line("Is host: false").encode()[:-1]
        path.write_bytes(before + complete + after)
        with patch.object(stats, "TAIL_BYTES", 1000):
            report = stats.read_log(path)
        self.assertTrue(report["partial"])
        self.assertEqual(report["events"], {"host_starts": 1})
        symlink = self.root / "other.log"
        symlink.symlink_to(path)
        self.assertEqual(stats.read_log(symlink), {"unavailable": True})

    def test_linux_update_follows_active_not_pending_or_newest_folder(self):
        bundles = self.root / "bundles"
        base = bundles / "5.1.0"
        updates = base / ".foxy-updates"
        sessions = self.root / "sessions"
        live = sessions / "20261227-223456-abc123"
        live.mkdir(parents=True)
        os.utime(live, (3, 3))

        def candidate(folder, when):
            log = folder / "Linux-x86_64/ew_log.txt"
            log.parent.mkdir(parents=True)
            log.write_text(motion())
            os.utime(log, (when, when))
            return log

        def descriptor(version):
            return (f"FOXY-RELEASE-1 {version}\n"
                    f"Windows {'A' * 24} 12 {'b' * 64} {'d' * 64}\n"
                    f"Linux {'B' * 24} 34 {'c' * 64} {'e' * 64}\n"
                    f"{'1' * 128}\n")

        original = candidate(base, 42)
        current = candidate(updates / ("v5.1.1-" + "c" * 16), 20)
        candidate(updates / ("v5.1.2-" + "c" * 16), 55)
        (updates / "pending").write_text(descriptor("5.1.2"))
        self.assertEqual(stats.recent(sessions, bundles, 2), [original])
        active = updates / "active"
        active.write_text(descriptor("5.1.1"))
        self.assertEqual(stats.recent(sessions, bundles, 2), [current])
        os.utime(current, (2, 2))
        self.assertEqual(stats.recent(sessions, bundles, 2), [live / "proxy.log"])
        for bad in (b"incomplete", b"\xff\n", b"x" * 1025, descriptor("../5.1.1").encode()):
            active.write_bytes(bad)
            self.assertIsNone(stats.live_linux_log(base))
        active.unlink()
        active.symlink_to(updates / "pending")
        self.assertIsNone(stats.live_linux_log(base))
        active.unlink()
        active.write_text(descriptor("5.1.1"))
        folder = current.parent.parent
        folder.rename(self.root / "external")
        folder.symlink_to(self.root / "external", target_is_directory=True)
        self.assertIsNone(stats.live_linux_log(base))
        active.unlink()  # rollback restores the original path
        self.assertEqual(stats.recent(sessions, bundles, 2), [original])

    def test_played_only_ignores_failed_starts_and_lobbies_but_includes_motion_tails(self):
        paths = [self.root / str(i) for i in range(5)]
        for path, msg in zip(paths[1:], [link(1000), line("New stream connected"), motion(), line("New stream connected")]):
            path.write_text(msg.rstrip() + "\n")
        self.assertEqual(len(stats.session_reports(paths, 3)), 3)
        seen = stats.session_reports(paths, 2, played_only=True)
        self.assertEqual(len(seen), 2)
        self.assertEqual(seen[0]["events"]["game_bridges"], 1)
        self.assertTrue(seen[1]["motion"])
        self.assertEqual(stats.session_reports([paths[0]] * 25 + paths[2:], 1, True), [])

    def test_only_newest_unarchived_launch_may_read_the_current_proxy(self):
        bundle = self.root / "bundle"
        sessions = self.root / "sessions"
        live = bundle / "5.0.0-test-02/Linux-x86_64/ew_log.txt"
        live.parent.mkdir(parents=True)
        live.write_text(line("Is host: true"))
        a = sessions / "20261227-223456-abc123"
        b = sessions / "20261227-223458-deF567"
        for path in (a, b, sessions / "unrelated"):
            path.mkdir(parents=True)
        (a / "proxy.log").write_text(line("Is host: false"))
        os.utime(live, (12, 12))
        self.assertNotIn(live, stats.recent(sessions, bundle, 2))
        os.utime(b, (3, 3))
        self.assertEqual(stats.recent(sessions, bundle, 1), [live])
        (b / "proxy.log").write_text(live.read_text())
        self.assertEqual(stats.recent(sessions, bundle, 3), [b / "proxy.log", a / "proxy.log"])


if __name__ == "__main__":
    unittest.main()
