#!/usr/bin/env python3
"""Read local Foxy EW logs and print only allow-listed aggregate counters.

Without arguments scan recent sessions of the Linux shortcut, newest first.
For a portable build pass one or more ew_log.txt or archived proxy.log files.
Never print log text, session names, timestamps, peer identifiers or addresses.
"""
import argparse
from collections import Counter
import json
import math
import os
from pathlib import Path
import re
import stat

TAIL_BYTES = 32 * 1024 * 1024  # same cap as the Linux shortcut
LINE_BYTES = 16 * 1024
ENTRY = re.compile(
    r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z\s+"
    r"(INFO|WARN|ERROR|DEBUG)\s+([\w:]+): (.*)$"
)
PRESSURE = re.compile(
    r"Adaptive sync pressure ([0-3]), (\d{1,12}) bytes, oldest "
    r"(\d{1,10}(?:\.\d{1,9})?)(ns|µs|us|ms|s), unsent (\d{1,12}) bytes for "
)
BACKLOG = re.compile(
    r"Backlog for [0-9]{1,20}, (\d{1,12}) bytes, oldest "
    r"(\d{1,10}(?:\.\d{1,9})?)(ns|µs|us|ms|s), merged "
)
UNIT_MS = {"ns": 1e-6, "µs": .001, "us": .001, "ms": 1, "s": 1000}
EVENTS = {
    "Is host: false": "guest_starts",
    "Is host: true": "host_starts",
    "New stream connected": "game_bridges",
    "Settings sent": "settings_sent",
    "Verified membership of the original Steam lobby": "lobby_recovered",
    "Steam membership disconnected, retrying the original lobby": "lobby_lost",
    "Steam membership verification timed out": "lobby_timeout",
}
PREFIXES = {
    "Lost game bridge: ": "game_bridge_closed",
    "Verified stream resumed with ": "stream_resumed",
    "Stopped unsafe stream for ": "stream_stopped",
    "Could not join lobby: ": "join_failed",
    "Microphone callback failed: ": "microphone_warnings",
    "Voice input unavailable: ": "no_microphone",
}


def number(value):
    """Treat absent and invalid measurements as missing, never as good links."""
    if value and re.fullmatch(r"[0-9]{1,12}", value):
        return int(value)
    return None


# Match only the numeric log format emitted by net/motion_log.rs. In
# particular, these slots have no relation to foxy_link target numbers.
MOTION = re.compile(
    r"slot=([0-9]{1,5}) fps=(-1|[0-9]{1,4}) fps_age_ms=(-1|[0-9]{1,7}) "
    r"position_age_ms=(-1|[0-9]{1,7}) positions_hz=(-1|[0-9]{1,5}) "
    r"max_gap_ms=(-1|[0-9]{1,7}) moving=(-1|0|1) dc=([01]) sample_ms=([0-9]{1,7})"
    r"(?: casts=([0-9]{1,7}) projectiles=([0-9]{1,7}) peak_projectiles=([0-9]{1,7}))?"
)
MODES = {
    "Shared": "общее здоровье",
    "LocalNormal": "личное здоровье, сразу призрак",
    "LocalAlternate": "сердце с переходом в призрака",
    "LocalHeartOnly": "только сердце, без таймера",
    "LocalPermadeath": "без возрождения",
    "PvP": "PvP",
}
RULES = re.compile(r"Applied Noita rules mode=([A-Za-z]+) dont_run=(true|false) share_gold=(true|false)")


def p50(values):
    # Same nearest-rank convention as RTT.
    return sorted(values)[(len(values) - 1) // 2] if values else None


class Motion:
    def __init__(self):
        self.fps, self.hz = [], []
        self.samples = self.disconnected = self.stale = self.still = self.silent = 0
        self.max_gap = self.max_age = -1
        self.shot_samples = self.shot_window_ms = 0
        self.casts = self.projectiles = self.peak_projectiles = 0

    def add(self, fps, fps_age, age, hz, gap, moving, dc, window, shots=None):
        self.samples += 1
        # These are local counts over the interval. A stale FPS value or
        # disconnect at its end does not invalidate already observed shots.
        if shots is not None:
            casts, projectiles, peak = shots
            self.shot_samples += 1
            self.shot_window_ms += window
            self.casts += casts
            self.projectiles += projectiles
            self.peak_projectiles = max(self.peak_projectiles, peak)
        if dc:
            self.disconnected += 1
            return
        if fps >= 0 and fps_age > 5000:
            self.stale += 1
        elif fps >= 0 and fps_age >= 0:
            self.fps.append(fps)
        if hz >= 0:
            self.hz.append(hz)
            # Rounded Hz can be zero even when one packet arrived.
            if hz == 0 and (age == -1 or age >= window):
                self.silent += 1
            elif moving == 0 and 0 <= age < window:
                self.still += 1
        self.max_gap = max(self.max_gap, gap)
        self.max_age = max(self.max_age, age)

    def report(self, bridge, slot):
        row = dict(bridge=bridge, slot=slot, samples=self.samples, disconnected_samples=self.disconnected,
                    stale_fps_samples=self.stale, fps_samples=len(self.fps),
                    missing_fps_samples=self.samples - self.disconnected - self.stale - len(self.fps),
                    fps_p50=p50(self.fps), fps_min=min(self.fps, default=None),
                    fps_below_50=sum(f < 50 for f in self.fps), fps_at_most_30=sum(f <= 30 for f in self.fps),
                    positions_hz_p50=p50(self.hz), no_pose_windows=self.silent, static_windows=self.still,
                    max_gap_ms=self.max_gap if self.max_gap >= 0 else None,
                    max_position_age_ms=self.max_age if self.max_age >= 0 else None)
        if self.shot_samples:
            # Use measured time, including idle intervals but never legacy
            # rows without counters. Window lengths vary with frame time.
            row.update(shot_samples=self.shot_samples, shot_window_ms=self.shot_window_ms,
                       casts=self.casts, projectiles=self.projectiles, peak_projectiles=self.peak_projectiles,
                       casts_per_second=round(1000 * self.casts / self.shot_window_ms, 4),
                       projectiles_per_second=round(1000 * self.projectiles / self.shot_window_ms, 4))
        return row


def summarize(lines):
    events = Counter()
    rtt = []
    debug_rtt = []
    peak = {}
    quality = {}
    motion = {}
    rules = None
    bridge = 0

    def maximum(key, value):
        if value is not None:
            peak[key] = max(peak.get(key, 0), value)

    for line in lines:
        record = ENTRY.match(line)
        if not record:
            continue
        level, target, msg = record.groups()
        if level in ("WARN", "ERROR"):
            events[level.lower()] += 1
        if target == "foxy_motion" and level == "INFO":
            match = MOTION.fullmatch(msg)
            if not match:
                continue
            fields = match.groups()
            slot, fps, fps_age, age, hz, gap, moving, dc, window = map(int, fields[:9])
            shots = tuple(map(int, fields[9:])) if fields[9] is not None else None
            if (slot > 65535 or fps > 1000 or hz > 10000 or window < 1
                    or max(fps_age, age, gap, window) > 3600000):
                continue
            bridge = bridge or 1  # bounded tail may begin mid-run
            key = (bridge, slot)
            if key not in motion:
                if len(motion) >= 4096:
                    events["motion_samples_skipped"] += 1
                    continue
                motion[key] = Motion()
            motion[key].add(fps, fps_age, age, hz, gap, moving, dc, window, shots)
            continue
        if target == "foxy_link" and msg.startswith(("link ", "quic ")):
            fields = dict(x.split("=", 1) for x in msg.split() if "=" in x)
            us = number(fields.get("rtt_us"))
            # A lab capture may log the same path twice at different rates.
            # Only use legacy DEBUG counters in the absence of INFO telemetry.
            if msg.startswith("quic "):
                if us is not None:
                    debug_rtt.append(us)
                continue
            transport = fields.get("transport")
            if transport not in ("steam", "quic"):
                continue
            events[transport + "_samples"] += 1
            if fields.get("state") in ("busy", "recovering", "failed", "joining"):
                events[fields["state"] + "_samples"] += 1
            if us is not None:
                rtt.append(us)
            for key in ("bytes", "unsent", "age_ms", "silence_ms", "retries", "lost", "sent"):
                maximum("link_" + key, number(fields.get(key)))
            for key in ("quality_local", "quality_remote"):
                raw = fields.get(key, "")
                if re.fullmatch(r"0(?:\.[0-9]{1,9})?|1(?:\.0{1,9})?", raw):
                    quality[key] = min(quality.get(key, 1), float(raw))
            continue
        if not (target == "noita_proxy::net" or target.startswith("noita_proxy::net::")):
            continue
        if target == "noita_proxy::net" and level == "INFO":
            if msg == "New stream connected":
                # Slot numbers can be reassigned after a new game connects.
                bridge += 1
                rules = None
            applied = RULES.fullmatch(msg)
            if applied and applied[1] in MODES:
                rules = dict(mode=applied[1], dont_run=applied[2] == "true", share_gold=applied[3] == "true")
        if msg in EVENTS:
            events[EVENTS[msg]] += 1
        for prefix, event in PREFIXES.items():
            if msg.startswith(prefix):
                events[event] += 1
        if level in ("WARN", "ERROR"):
            for name in ("LimitExceeded", "NoConnection"):
                if re.search(r"\b" + name + r"\b", msg):
                    events[name] += 1
        proof = re.fullmatch(r"EW integrity peer \S+: (verified|mismatch|unverified)", msg)
        if proof:
            events["integrity_" + proof[1]] += 1
        stalled = BACKLOG.match(msg) if target == "noita_proxy::net::session" else None
        if stalled:
            events["backlog_reports"] += 1
            maximum("peer_queue_bytes", int(stalled[1]))
            maximum("peer_queue_oldest_ms", round(float(stalled[2]) * UNIT_MS[stalled[3]], 3))
        load = PRESSURE.match(msg)
        if load:
            events["pressure_" + load[1]] += 1
            maximum("queue_bytes", int(load[2]))
            maximum("queue_oldest_ms", round(float(load[3]) * UNIT_MS[load[4]], 3))
            maximum("queue_unsent_bytes", int(load[5]))

    if not events["steam_samples"] and not events["quic_samples"] and debug_rtt:
        events["quic_debug_samples"] = len(debug_rtt)
        rtt = debug_rtt
    rtt.sort()
    # Nearest rank over logged samples. No interpolation or timeout substitution.
    def percentile(p):
        return rtt[math.ceil(p * len(rtt)) - 1] / 1000 if rtt else None

    return {"events": dict(events), "observed_max": peak, "quality_min": quality,
            "motion": [row.report(*key) for key, row in sorted(motion.items())], "rules": rules,
            "rtt_samples": len(rtt), "rtt_ms_p50": percentile(.50), "rtt_ms_p95": percentile(.95)}


def read_log(path):
    """Take a bounded snapshot even when the proxy is writing concurrently."""
    try:
        flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
        if path.is_symlink() or not path.is_file():
            raise ValueError
        with os.fdopen(os.open(path, flags), "rb") as stream:
            meta = os.fstat(stream.fileno())
            if not stat.S_ISREG(meta.st_mode):
                raise ValueError
            remaining = min(meta.st_size, TAIL_BYTES)
            truncated = meta.st_size > remaining
            stream.seek(meta.st_size - remaining)

            def lines():
                nonlocal remaining, truncated
                skipping = truncated
                while remaining:
                    data = stream.readline(min(remaining, LINE_BYTES))
                    if not data:
                        truncated = True
                        break
                    remaining -= len(data)
                    complete = data.endswith(b"\n")
                    if complete and not skipping:
                        yield data.rstrip(b"\r\n").decode("utf-8", "replace")
                    elif not complete:
                        truncated = True
                    skipping = not complete

            report = summarize(lines())
            report["partial"] = truncated or meta.st_size == TAIL_BYTES
            return report
    except (OSError, ValueError):
        return {"unavailable": True}


def live_linux_log(bundle):
    """Use only the active version's log. A prepared update has not run yet."""
    try:
        updates = bundle / ".foxy-updates"
        active = updates / "active"
        if bundle.is_symlink() or not bundle.is_dir() or updates.is_symlink() or active.is_symlink():
            return None
        if active.exists():
            # The launcher authenticates this file. We only need a bounded
            # path hint, matching Release::folder in src/update/manifest.rs.
            flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
            if not active.is_file():
                return None
            with os.fdopen(os.open(active, flags), "rb") as stream:
                if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
                    return None
                raw = stream.read(1025)
            if len(raw) > 1024 or not raw.endswith(b"\n"):
                return None
            header, _, linux, _ = raw.decode("ascii").splitlines()
            version = re.fullmatch(r"FOXY-RELEASE-1 ([0-9]{1,5}\.[0-9]{1,5}\.[0-9]{1,5})", header)
            record = re.fullmatch(r"Linux [A-Za-z0-9_-]{20,100} [0-9]{1,9} ([a-f0-9]{64}) [a-f0-9]{64}", linux)
            if not version or not record:
                return None
            bundle = updates / f"v{version[1]}-{record[1][:16]}"
            if bundle.is_symlink():
                return None
        platform = bundle / "Linux-x86_64"
        log = platform / "ew_log.txt"
        if not platform.is_symlink() and not log.is_symlink() and log.is_file():
            return log.stat().st_mtime_ns, log
    except (OSError, ValueError):
        # A concurrent update or an incomplete pointer must not cause a
        # fallback to another version's stale log, or hide other sessions.
        pass
    return None


def recent(root, bundles, limit):
    """Prefer archived logs. Count a still-open shortcut session just once."""
    if not root.is_dir():
        return []
    dirs = sorted((p for p in root.iterdir() if not p.is_symlink() and p.is_dir()
                   and re.fullmatch(r"[0-9]{8}-[0-9]{6}-[A-Za-z0-9]+", p.name)),
                  reverse=True)[:limit]
    paths = [p / "proxy.log" for p in dirs]
    if dirs and not paths[0].exists() and not (dirs[0] / "summary.txt").exists():
        # A previous launch's ew_log.txt can still exist if this starter failed.
        # The wrapper makes the session directory before starting the process.
        since = dirs[0].stat().st_mtime_ns
        live = max((item for bundle in bundles.glob("*")
                    if (item := live_linux_log(bundle)) is not None), default=None)
        if live and live[0] >= since:
            paths[0] = live[1]
    return paths


def motion_text(report):
    details = []
    rules = report.get("rules")
    if rules:
        mode = rules["mode"]
        text = f"  Последний применённый режим — {MODES[mode]}"
        if mode in ("LocalAlternate", "LocalHeartOnly"):
            text += ", сердце стоит на месте" if rules["dont_run"] else ", сердце может убегать"
        text += ", общий доход и личные траты" if rules["share_gold"] else ", раздельный доход"
        details.append(text)
    rows = report.get("motion", [])
    if rows:
        details.append("  Номера игроков из панели «Диагностика» независимы от номеров соединений. #0 — вы.")
        details.append("  В статистике FPS учтены только замеры не старше 5 с, пока игрок на связи.")
        details.append("  Для #0 считаются созданные позиции, для остальных — полученные.")
        if any("shot_samples" in r for r in rows):
            details.append("  Выстрелы и снаряды подсчитаны на этом компьютере за интервалы с такими замерами.")

    def value(x, unit=""):
        return "—" if x is None else f"{x}{unit}"

    for r in rows:
        details.append(
            f"  Подключение игры {r['bridge']}, #{r['slot']} — FPS p50 / минимум "
            f"{value(r['fps_p50'])} / {value(r['fps_min'])}, свежих {r['fps_samples']}/{r['samples']}, "
            f"ниже 50 — {r['fps_below_50']}, из них ≤30 — {r['fps_at_most_30']}, "
            f"устарели {r['stale_fps_samples']}, без данных {r['missing_fps_samples']}, "
            f"вне сети {r['disconnected_samples']}\n"
            f"    Позиций/с p50 — {value(r['positions_hz_p50'])}, макс. пауза {value(r['max_gap_ms'], ' мс')}, "
            f"макс. возраст {value(r['max_position_age_ms'], ' мс')}, "
            f"интервалов без позиций {r['no_pose_windows']}, без движения {r['static_windows']}"
        )
        if "shot_samples" in r:
            seconds = f"{r['shot_window_ms'] / 1000:.3f}".rstrip("0").rstrip(".")
            details.append(
                f"    За {seconds} с ({r['shot_samples']}/{r['samples']} интервалов) "
                f"выстрелов палочкой — {r['casts']} ({r['casts_per_second']:g}/с), "
                f"снарядов — {r['projectiles']} ({r['projectiles_per_second']:g}/с), "
                f"максимум за кадр — {r['peak_projectiles']}"
            )
    skipped = report["events"].get("motion_samples_skipped")
    if skipped:
        details.append(f"  Достигнут предел строк отчёта, пропущено замеров движения {skipped}")
    return "".join(text + "\n" for text in details)


def render(index, report):
    if report.get("unavailable"):
        return f"№{index}  Журнал недоступен"
    e = Counter(report["events"])
    peak = report["observed_max"]
    label = " (фрагмент)" if report.get("partial") else ""
    rtt = (f'{report["rtt_ms_p50"]} / {report["rtt_ms_p95"]} мс' if report["rtt_samples"]
           else "нет измерений")
    queue = (f'{peak["queue_bytes"]} Б, возраст {peak["queue_oldest_ms"]} мс'
             if "queue_bytes" in peak else "нет измерений")
    quality = report["quality_min"]
    detail = motion_text(report)
    if e["steam_samples"] or e["quic_samples"]:
        detail += (f"  Замеры соединения — Steam {e['steam_samples']}, QUIC {e['quic_samples']}, "
                   f"из них при восстановлении {e['recovering_samples']}\n")
    if quality:
        local = quality.get("quality_local", "—")
        remote = quality.get("quality_remote", "—")
        detail += f"  Минимальная оценка Steam здесь / у партнёра — {local} / {remote}\n"
    if e["backlog_reports"]:
        detail += (f"  Предупреждений об очередях отдельных участников — {e['backlog_reports']}. "
                   f"Максимум {peak['peer_queue_bytes']} Б, возраст до {peak['peer_queue_oldest_ms']} мс\n")
    if "link_lost" in peak:
        detail += f"  Максимальное показание счётчика потерь QUIC — {peak['link_lost']}\n"
    return (f"№{index}{label}  Входы гостем {e['guest_starts']}, хостом {e['host_starts']}, "
            f"подключения игры {e['game_bridges']}, проверки файлов {e['integrity_verified']}, "
            f"расхождения {e['integrity_mismatch']}\n"
            f"  RTT p50 / p95 по всем замерам этой сессии ({report['rtt_samples']}) — {rtt}\n"
            f"{detail}  Пики очереди при сменах нагрузки — {queue}. Переходов на уровень 3 — {e['pressure_3']}\n"
            f"  Потери лобби {e['lobby_lost']}, возвраты {e['lobby_recovered']}, "
            f"возобновления потока {e['stream_resumed']}, остановки {e['stream_stopped']}\n"
            f"  LimitExceeded {e['LimitExceeded']}, NoConnection {e['NoConnection']}, "
            f"ошибок {e['error']}, предупреждений {e['warn']}, "
            f"из них микрофон {e['microphone_warnings'] + e['no_microphone']}")


def session_reports(logs, limit, played_only=False):
    """Scan at most the 25 most recent launches, stopping after enough games."""
    reports = []
    for i, path in enumerate(logs):
        if i >= 25:
            break
        report = read_log(path)
        # A long session can start before the bounded tail. A valid motion
        # sample still proves that the game attached, unlike lobby RTT alone.
        if played_only and not (report.get("events", {}).get("game_bridges") or report.get("motion")):
            continue
        reports.append(report)
        if len(reports) >= limit:
            break
    return reports


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="*", type=Path)
    parser.add_argument("--limit", type=int, default=5, help="1–25 sessions (default 5)")
    parser.add_argument("--json", action="store_true", help="include all available counters")
    parser.add_argument("--played-only", action="store_true",
                        help="skip empty and lobby-only launches among the 25 most recent logs")
    args = parser.parse_args()
    if not 1 <= args.limit <= 25:
        parser.error("--limit must be 1–25")
    home = Path.home() / ".local"
    try:
        logs = args.logs or recent(home / "state/foxy-ew/sessions", home / "opt/foxy-ew",
                                   25 if args.played_only else args.limit)
    except OSError:
        return 1
    reports = session_reports(logs, args.limit, args.played_only)
    if args.json:
        print(json.dumps(reports, sort_keys=True))
    else:
        for i, report in enumerate(reports, start=1):
            print(render(i, report))
        print("Счётчики относятся к записям журнала. Возраст очереди не измеряет пинг."
              if reports else "Журналы сеансов не найдены.")
    return 0 if any(not r.get("unavailable") for r in reports) else 1


if __name__ == "__main__":
    raise SystemExit(main())
