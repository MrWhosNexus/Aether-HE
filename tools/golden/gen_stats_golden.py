"""Golden stats data for rust/aether-stats: what the Python reference
(telemetry.py + analytics.py, and the bridge methods' logic in app_web.py)
produces for scripted scenarios. Reference only; no HID, no network.

Scenarios are lists of ops replayed by BOTH this script (against the real
telemetry.Telemetry, in a temp folder) and rust/aether-stats/tests/golden.rs;
every op that yields something records its result in "expect".

Run (from the repo root):  python tools/golden/gen_stats_golden.py
Writes rust/aether-stats/tests/golden/stats.json
"""
import datetime
import json
import os
import shutil
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
import analytics  # noqa: E402
import device_state  # noqa: E402
import telemetry  # noqa: E402

km = device_state.KeyMap()
CODE_OF = km.code_of
IOC = km.index_of_code
TODAY0 = "2026-12-13"
UNAVAILABLE = {"ok": False, "error": "key statistics are unavailable"}


def clamp_days(days):  # app_web._clamp_stats_days
    if isinstance(days, bool) or not isinstance(days, int):
        return 1
    return max(1, min(telemetry.KEEP_DAYS, days))


def bl(buckets):
    """{bucket: agg} -> sorted [{idx, act, agg}] (JSON friendly)."""
    items = []
    for b, a in buckets.items():
        idx, act = (b if isinstance(b, tuple) else (b, None))
        items.append({"idx": idx, "act": act, "agg": a})
    items.sort(key=lambda e: (e["idx"], -1 if e["act"] is None else e["act"]))
    return items


def mk_bucket_map(items):
    """[[idx, act|None, agg], ...] -> {bucket: agg}."""
    out = {}
    for idx, act, agg in items:
        out[idx if act is None else (idx, act)] = agg
    return out


class Scenario:
    def __init__(self, name, ops, start=TODAY0):
        self.name, self.ops, self.expect = name, ops, []
        self.dir = tempfile.mkdtemp(prefix="aether-stats-golden-")
        self.root = os.path.join(self.dir, "stats")
        self.date = start
        self.t = 100.0
        self.tel = telemetry.Telemetry(self.root, board=None, today=lambda: self.date,
                                       flush_interval_s=0)

    def files(self):
        if not os.path.isdir(self.root):
            return {}
        out = {}
        for n in sorted(os.listdir(self.root)):
            with open(os.path.join(self.root, n), "r", encoding="utf-8") as fh:
                out[n] = fh.read()
        return out

    def snapshot(self, days, game):
        today = datetime.date.fromisoformat(self.date)
        dates = [(today - datetime.timedelta(days=k)).isoformat() for k in range(max(1, days))]
        return {
            "load_day": {d: self.tel.load_day(d) for d in dates},
            "load_day_buckets": {d: bl(self.tel.load_day_buckets(d, game)) for d in dates},
            "aggregate": self.tel.aggregate(days),
            "recent_buckets": [{"date": d, "buckets": bl(b)}
                               for d, b in self.tel.recent_buckets(days, game)],
            "games_seen": self.tel.games_seen(days),
        }

    def run(self):
        tel = self.tel
        for op in self.ops:
            k = op["op"]
            if k == "board":
                tel.set_board(op["slug"])
            elif k == "enabled":
                tel.set_enabled(op["on"])
            elif k == "date":
                self.date = op["value"]
            elif k == "game":
                tel.set_game(op["name"])
            elif k == "act":
                tel.set_actuation({int(i): mm for i, mm in op["map"].items()})
            elif k == "forget":
                tel.forget_actuation(op["idxs"])
            elif k == "abort":
                tel.abort_open()
            elif k == "feed":
                tel.feed(op["idx"], op["mm"], op["t"])
            elif k == "press":
                for _ in range(op["n"]):
                    t0 = self.t
                    tel.feed(op["idx"], op["peak_mm"] / 2, t0)
                    tel.feed(op["idx"], op["peak_mm"], t0 + op["rise_ms"] / 1000)
                    tel.feed(op["idx"], 0.0, t0 + op["rise_ms"] / 1000 + 0.05)
                    self.t += 1.0
            elif k == "write_file":
                os.makedirs(self.root, exist_ok=True)
                with open(os.path.join(self.root, op["name"]), "w", encoding="utf-8",
                          newline="") as fh:
                    fh.write(op["text"])
            elif k == "flush":
                ok = tel.flush()
                self.expect.append({"ok": ok, "files": self.files()})
            elif k == "clear":
                n = tel.clear()
                self.expect.append({"deleted": n, "files": self.files()})
            elif k == "snapshot":
                self.expect.append(self.snapshot(op["days"], op.get("game")))
            elif k == "stats":  # Api.get_stats
                days = clamp_days(op["days"])
                keys, totals = {}, {"presses": 0, "shallow": 0, "barely": 0, "bottom": 0}
                for idx, agg in tel.aggregate(days).items():
                    code = CODE_OF(idx)
                    keys[code or f"idx{idx}"] = agg
                    for f in totals:
                        totals[f] += agg[f]
                self.expect.append({"ok": True, "enabled": tel.enabled,
                                    "supported": op["supported"], "board": tel.board,
                                    "days": days, "keys": keys, "totals": totals})
            elif k == "analytics":  # Api.get_analytics
                days = clamp_days(op["days"])
                game = op.get("game")
                game = telemetry.clean_game(game) if game else None
                out = analytics.summarize(
                    tel.recent_buckets(max(days, analytics.DAILY_DAYS), game), CODE_OF, days)
                out.update(ok=True, enabled=tel.enabled, supported=op["supported"],
                           board=tel.board, days=days, game=game,
                           games=tel.games_seen(days), currentGame=tel.game)
                self.expect.append(out)
            elif k == "tune":  # Api.get_tune_suggestions
                out = {"ok": True, "enabled": tel.enabled, "supported": op["supported"],
                       "min_presses": analytics.MIN_PRESSES,
                       "window_days": analytics.TUNE_WINDOW_DAYS,
                       "read_back": False, "suggestions": [], "notes": []}
                if op["supported"]:
                    act = tel.actuation()
                    trig = {int(i): tuple(v) for i, v in op["trig"].items()}
                    out["read_back"] = bool(act) and bool(trig)
                    days = [d for _, d in tel.recent_buckets(analytics.TUNE_WINDOW_DAYS)]
                    out.update(analytics.suggest(analytics.rated_at(days, act), act,
                                                 trig, IOC))
                self.expect.append(out)
            else:
                raise SystemExit(f"unknown op {k}")
        shutil.rmtree(self.dir, ignore_errors=True)
        return {"name": self.name, "start": TODAY0 if self.date is None else None,
                "ops": self.ops, "expect": self.expect}


# ------------------------------------------------------------------ op helpers
def press(idx, peak, n=1, rise=60):
    return {"op": "press", "idx": idx, "peak_mm": peak, "n": n, "rise_ms": rise}


def feeds(idx, seq, t0=0.0, dt=0.01):
    return [{"op": "feed", "idx": idx, "mm": mm, "t": round(t0 + i * dt, 6)}
            for i, mm in enumerate(seq)]


def act(**kv):
    return {"op": "act", "map": {str(k): v for k, v in kv.items()}}


def actmap(codes, mm):
    return {"op": "act", "map": {str(IOC[c]): mm for c in codes}}


def trigmap(codes, trig):
    return {str(IOC[c]): trig for c in codes}


def day_file(date, boards, games=None, version=1, sort=True):
    doc = {"version": version, "date": date, "boards": boards}
    if games is not None:
        doc["games"] = games
    return json.dumps(doc, sort_keys=sort, separators=(",", ":"))


def agg(presses=0, shallow=0, barely=0, bottom=0, unrated=0, ttp=0, hist=None):
    a = telemetry.empty_agg()
    a.update(presses=presses, shallow=shallow, barely=barely, bottom=bottom,
             unrated=unrated, ttp_ms=ttp)
    for b, c in (hist or {}).items():
        a["hist"][b] = c
    return a


def dstr(base, k):
    return (datetime.date.fromisoformat(base) - datetime.timedelta(days=k)).isoformat()


# ------------------------------------------------------------------ scenarios
def sc_basic():
    ops = [{"op": "board", "slug": "win60"}, {"op": "date", "value": TODAY0},
           press(14, 1.9, 3)]                                  # actuation unknown -> unrated
    ops += [act(**{"14": 1.5, "15": 1.5}),
            press(14, 1.2, 2), press(14, 1.55, 2), press(14, 1.6, 1), press(14, 1.61, 1),
            press(14, 2.5, 3), press(14, 3.35, 2), press(14, 3.3, 1), press(14, 5.0, 1),
            press(15, 0.12), press(15, 0.15), press(15, 0.16),
            act(**{"14": 1.2}), press(14, 1.3, 2),
            {"op": "forget", "idxs": [15]}, press(15, 2.0, 1, 1500),   # ttp capped at 1000
            {"op": "act", "map": {"16": 0, "17": -1, "18": 1.0049999, "19": 2.675}},
            press(16, 1.0), press(18, 1.0), press(19, 2.8, 2, 0)]
    # raw 0.125 mm*100 = 12.5 -> 12 (ties to even), 1.125 -> 112; re-press split; trough logic
    ops += feeds(20, [0.045, 0.055, 0.125, 1.125, 1.5, 1.4, 0.9, 0.95, 1.0, 1.3, 1.31, 0.0])
    ops += feeds(21, [2.0, 1.0, 2.0, 1.0, 0.6, 1.0, 1.3, 0.0], t0=50.0, dt=0.1)
    ops += feeds(22, [1.0, 1.04, 0.0], t0=70.0)                # only noise-level wiggle then end
    ops += feeds(23, [1.0, 1.2], t0=80.0)                      # left open
    ops += [{"op": "snapshot", "days": 1}, {"op": "flush"}, {"op": "snapshot", "days": 3},
            {"op": "stats", "days": 1, "supported": True},
            {"op": "analytics", "days": 14, "supported": True},
            {"op": "abort"}, {"op": "feed", "idx": 23, "mm": 0.0, "t": 90.0},
            {"op": "flush"},
            # a second board on the same day
            {"op": "board", "slug": "mini60"}, press(3, 1.0, 5), {"op": "snapshot", "days": 1},
            {"op": "flush"}, {"op": "snapshot", "days": 1},
            {"op": "board", "slug": "win60"}, {"op": "snapshot", "days": 1},
            # disabled / no board: nothing recorded
            {"op": "enabled", "on": False}, press(14, 2.0, 4), {"op": "enabled", "on": True},
            {"op": "board", "slug": None}, press(14, 2.0, 4), {"op": "board", "slug": "win60"},
            {"op": "flush"}, {"op": "snapshot", "days": 1}]
    return Scenario("basic", ops)


def sc_multiday():
    ops = [{"op": "board", "slug": "win60"}, act(**{"14": 1.5, "30": 2.0})]
    for k, d in enumerate(["2026-12-09", "2026-12-10", "2026-12-11", "2026-12-12"]):
        ops += [{"op": "date", "value": d}, press(14, 1.2 + 0.3 * k, 3 + k),
                press(30, 2.2, 2), {"op": "flush"}]
    ops += [{"op": "date", "value": TODAY0}, press(14, 1.8, 4), press(30, 0.5, 1)]  # pending
    ops += [{"op": "snapshot", "days": 5}, {"op": "snapshot", "days": 2},
            {"op": "stats", "days": 3, "supported": True},
            {"op": "stats", "days": 90, "supported": False},
            {"op": "stats", "days": 0, "supported": True},
            {"op": "stats", "days": 1000, "supported": True},
            {"op": "stats", "days": True, "supported": True},
            {"op": "stats", "days": "7", "supported": True},
            {"op": "stats", "days": 2.0, "supported": True},
            {"op": "stats", "days": None, "supported": True},
            {"op": "stats", "days": -5, "supported": True}]
    for days in (1, 3, 14, 15, 30, 90, 1000, 0, True, "x", None, 7.5):
        ops.append({"op": "analytics", "days": days, "supported": True})
    ops += [{"op": "flush"}, {"op": "snapshot", "days": 20}]
    return Scenario("multiday", ops)


def many_games(n, order):
    games = {}
    for i in order(range(n)):
        games[f"g{i:02d}"] = {"win60": {"7": agg(presses=i + 1, hist={10: i + 1})}}
    return games


def sc_games():
    ops = [{"op": "board", "slug": "win60"}, act(**{"14": 1.5}),
           {"op": "game", "name": "Halo"}, press(14, 2.0, 3), press(14, 1.0, 2),
           {"op": "game", "name": "Café ☃ \U0001F600"}, press(14, 2.1, 2),
           {"op": "game", "name": "  padded name  "}, press(14, 2.2, 1),
           {"op": "game", "name": "​\u0007"}, press(14, 2.0, 1),      # not printable -> None
           {"op": "game", "name": "x" * 80}, press(14, 2.0, 1),
           {"op": "game", "name": None}, press(14, 2.0, 2),
           {"op": "snapshot", "days": 1, "game": "Halo"},
           {"op": "snapshot", "days": 1, "game": "nope"},
           {"op": "flush"},
           {"op": "snapshot", "days": 1, "game": "Halo"},
           {"op": "snapshot", "days": 1, "game": "Café ☃ \U0001F600"},
           {"op": "analytics", "days": 14, "supported": True, "game": "Halo"},
           {"op": "analytics", "days": 14, "supported": True, "game": "  Halo "},
           {"op": "analytics", "days": 14, "supported": True, "game": ""},
           {"op": "analytics", "days": 14, "supported": True, "game": "​"},
           {"op": "game", "name": "Halo"}, press(14, 2.0, 1),
           {"op": "analytics", "days": 3, "supported": False}]
    # per-day game cap: a file holding 40 games (written in descending name order):
    # a NEW game is dropped on flush, an existing one is extended.
    ops += [{"op": "date", "value": "2026-12-12"},
            {"op": "write_file", "name": "2026-12-12.json",
             "text": day_file("2026-12-12", {"win60": {"7": agg(presses=1, hist={10: 1})}},
                              many_games(40, lambda r: reversed(list(r))), sort=False)},
            {"op": "game", "name": "BrandNew"}, press(14, 2.0, 2),
            {"op": "game", "name": "g05"}, press(14, 2.0, 2),
            {"op": "flush"}, {"op": "snapshot", "days": 2, "game": "g05"},
            {"op": "snapshot", "days": 2, "game": "BrandNew"}]
    # reading a file with 42 games takes only the first 40 in FILE order
    ops += [{"op": "date", "value": "2026-12-11"},
            {"op": "write_file", "name": "2026-12-11.json",
             "text": day_file("2026-12-11", {}, many_games(42, lambda r: reversed(list(r))),
                              sort=False)},
            {"op": "board", "slug": "win60"},
            {"op": "snapshot", "days": 1, "game": "g41"},
            {"op": "snapshot", "days": 1, "game": "g02"},
            {"op": "snapshot", "days": 1, "game": "g01"},
            {"op": "analytics", "days": 1, "supported": True}]
    # games_seen ordering: busiest first, ties by lower-cased name, then first seen
    ops += [{"op": "date", "value": "2026-12-10"},
            {"op": "write_file", "name": "2026-12-10.json",
             "text": day_file("2026-12-10", {}, {
                 "beta": {"win60": {"1": agg(presses=5)}},
                 "Alpha": {"win60": {"1": agg(presses=5)}},
                 "alpha": {"win60": {"1": agg(presses=5)}},
                 "Zed": {"win60": {"1": agg(presses=9)}},
                 "other": {"mini60": {"1": agg(presses=99)}}}, sort=False)},
            {"op": "analytics", "days": 1, "supported": True}]
    return Scenario("games", ops)


def sc_legacy_files():
    good = agg(presses=5, shallow=1, barely=2, bottom=1, unrated=5, ttp=300, hist={10: 5, 3: 1})
    files = {
        "2026-12-13.json": day_file("2026-12-13", {"win60": {"14": good, "15@150": good}}),
        "2026-12-12.json": json.dumps({"version": 1, "date": "2026-12-12", "boards": {"win60": {
            "14": dict(good, extra=7, nested={"a": 1}),
            "14@150": dict(good, presses=-3, shallow=1.0, barely=True, bottom="9"),
            "05": good, "5@": good, "abc": good, "1234": good, "12@1234": good, "999": good,
            "7": {"presses": 4, "hist": [1, 2, 3]},
            "8": {"presses": 4, "hist": [0] * 33 + [True]},
            "9": {"presses": 4, "hist": [0] * 34 + [1]},
            "10": [1, 2, 3], "11": None, "12": {}}, "mini60": "nope", 5: 1}}),
        "2026-12-11.json": day_file("2026-12-11", {"win60": {"14": good}}, version=2),
        "2026-12-10.json": "{not json",
        "2026-12-09.json": json.dumps({"version": 1, "boards": [1, 2]}),
        "2026-12-08.json": json.dumps({"version": 1.0, "boards": {"win60": {"14": good}}}),
        "2026-12-07.json": json.dumps({"version": True, "boards": {"win60": {"14": good}}}),
        "2026-12-06.json": json.dumps([1, 2]),
        "2026-12-05.json": "",
        "2026-12-04.json": json.dumps({"version": 1, "boards": {"win60": {"14": good}},
                                       "games": {"A": {"win60": {"14": good}}, "": {"win60": {"14": good}},
                                                 "B": [1], "​A": {"win60": {"14": good}}}}),
        # old 4-digit/zero-padded duplicates: later key wins over the earlier one
        "2026-12-03.json": '{"version":1,"boards":{"win60":{"4":{"presses":1},"04":{"presses":2}}}}',
    }
    ops = [{"op": "board", "slug": "win60"}]
    for n, text in files.items():
        ops.append({"op": "write_file", "name": n, "text": text})
    ops += [{"op": "snapshot", "days": 12},
            {"op": "snapshot", "days": 12, "game": "A"},
            {"op": "stats", "days": 12, "supported": True},
            {"op": "analytics", "days": 12, "supported": True},
            # re-write: a flush rewrites a file touched today in canonical form
            {"op": "act", "map": {"14": 1.5}}, press(14, 2.0, 2), {"op": "flush"},
            {"op": "date", "value": "2026-12-12"}, press(14, 2.0, 2), {"op": "flush"}]
    return Scenario("legacy_files", ops)


def sc_prune():
    good = agg(presses=1, hist={10: 1})
    ops = [{"op": "board", "slug": "win60"}]
    for date in [dstr(TODAY0, 89), dstr(TODAY0, 90), dstr(TODAY0, 91), dstr(TODAY0, 400),
                 "2024-02-29", "2026-13-45", "2026-02-30"]:
        ops.append({"op": "write_file", "name": f"{date}.json",
                    "text": day_file(date, {"win60": {"3": good}})})
    ops += [{"op": "write_file", "name": "notes.json", "text": "{}"},
            {"op": "write_file", "name": "2020-01-01.json.tmp", "text": "{}"},
            {"op": "write_file", "name": "2026-12-13.txt", "text": "x"},
            press(3, 1.0, 1), {"op": "flush"},
            {"op": "snapshot", "days": 1}]
    return Scenario("prune", ops)


def sc_clear():
    good = agg(presses=1, hist={10: 1})
    ops = [{"op": "board", "slug": "win60"},
           {"op": "write_file", "name": "2026-12-13.json",
            "text": day_file("2026-12-13", {"win60": {"3": good}})},
           {"op": "write_file", "name": "2026-12-12.json",
            "text": day_file("2026-12-12", {"win60": {"3": good}})},
           {"op": "write_file", "name": "2026-12-11.json.tmp", "text": "{}"},
           {"op": "write_file", "name": "keep.json", "text": "{}"},
           {"op": "write_file", "name": "9999-99-99.json", "text": "{}"},
           press(3, 1.0, 2), {"op": "snapshot", "days": 2},
           {"op": "clear"}, {"op": "snapshot", "days": 2}, {"op": "flush"},
           {"op": "clear"}]
    return Scenario("clear", ops)


def tune_base(name, extra, trig_codes=None, trig=None, start=TODAY0):
    ops = [{"op": "board", "slug": "win60"}] + extra
    t = {}
    if trig_codes:
        t = trigmap(trig_codes, trig)
    ops += [{"op": "tune", "trig": t, "supported": True},
            {"op": "tune", "trig": t, "supported": False}]
    return Scenario(name, ops, start)


WASD = ["W", "A", "S", "D"]
LETTERS = [c for c in "QWERTYUIOPASDFGHJKLZXCVBNM" if c not in WASD]
MODS = ["LShift", "RShift", "LCtrl", "RCtrl", "LAlt", "RAlt", "LWin", "Menu", "Fn"]
FIXED = [0, None, None]


def sc_tune_wasd_shallow():
    ex = [actmap(WASD, 1.5)]
    for c in WASD:
        ex += [press(IOC[c], 2.4, 60), press(IOC[c], 1.2, 20)]
    return tune_base("tune_wasd_shallow", ex, WASD, FIXED)


def sc_tune_letters_deeper():
    ex = [actmap(LETTERS, 1.5)]
    for c in LETTERS:
        ex += [press(IOC[c], 1.55, 12), press(IOC[c], 2.5, 14)]
    return tune_base("tune_letters_deeper", ex, LETTERS, [0, 0.0, 0.0])


def sc_tune_letters_split():
    # Q has another actuation -> the letters group is skipped; keys are judged alone
    ex = [actmap(LETTERS, 1.5), actmap(["Q"], 1.6)]
    for c in LETTERS:
        ex += [press(IOC[c], 1.55, 12), press(IOC[c], 2.5, 14)]
    ex += [press(IOC["Q"], 1.65, 60), press(IOC["Q"], 2.5, 200),
           press(IOC["E"], 1.55, 300), press(IOC["E"], 2.5, 100),     # >25 % -> +0.20
           press(IOC["R"], 1.2, 40), press(IOC["R"], 2.5, 200)]       # shallow on a single key
    return tune_base("tune_letters_split", ex, LETTERS, FIXED)


def sc_tune_mixed_floor_data():
    ex = [actmap(LETTERS, 1.5)]
    for c in LETTERS:
        ex += [press(IOC[c], 1.55, 12), press(IOC[c], 1.2, 4), press(IOC[c], 2.5, 8)]
    ex += [actmap(["Space"], 0.3), press(IOC["Space"], 0.5, 240), press(IOC["Space"], 0.2, 40),
           actmap(MODS, 1.4)]
    for c in MODS:
        ex += [press(IOC[c], 2.0, 5)]
    ex += [actmap(WASD, 1.0)]
    for c in WASD:
        ex += [press(IOC[c], 0.9, 20), press(IOC[c], 3.0, 40)]
    return tune_base("tune_mixed_floor_data", ex, LETTERS + ["Space"] + MODS + WASD, FIXED)


def sc_tune_trig_mismatch_notready():
    ex = [actmap(WASD, 1.5)]
    for c in WASD:
        ex += [press(IOC[c], 2.4, 300), press(IOC[c], 1.2, 60)]
    ex += [actmap(MODS, 1.5), {"op": "forget", "idxs": [IOC["LShift"]]}]
    for c in MODS:
        ex += [press(IOC[c], 2.4, 250), press(IOC[c], 1.0, 50)]
    ops_trig = trigmap(WASD, FIXED)
    ops_trig[str(IOC["W"])] = [12, 0.1, 0.2]        # W has a different trigger -> no WASD group
    ops_trig.update(trigmap(MODS, [13, 0.3, 0.4]))
    ops = [{"op": "board", "slug": "win60"}] + ex
    ops += [{"op": "tune", "trig": ops_trig, "supported": True},
            {"op": "tune", "trig": {}, "supported": True}]
    return Scenario("tune_trig_mismatch_notready", ops)


def sc_tune_window_and_old_act():
    ops = [{"op": "board", "slug": "win60"}, {"op": "date", "value": "2026-11-20"},
           actmap(WASD, 1.5)]
    for c in WASD:
        ops += [press(IOC[c], 2.4, 100), press(IOC[c], 1.2, 40)]       # 23 days ago: outside
    ops += [{"op": "flush"}, {"op": "date", "value": "2026-12-01"}]     # 12 days ago: inside
    for c in WASD:
        ops += [press(IOC[c], 2.4, 30), press(IOC[c], 1.2, 10)]
    ops += [{"op": "flush"}, {"op": "date", "value": TODAY0}, actmap(WASD, 1.2)]  # changed
    for c in WASD:
        ops += [press(IOC[c], 2.4, 20)]
    ops += [{"op": "tune", "trig": trigmap(WASD, FIXED), "supported": True},
            actmap(WASD, 1.5),
            {"op": "tune", "trig": trigmap(WASD, FIXED), "supported": True},
            {"op": "forget", "idxs": [IOC[c] for c in WASD]},
            {"op": "tune", "trig": trigmap(WASD, FIXED), "supported": True}]
    return Scenario("tune_window_and_old_act", ops)


def sc_tune_ties():
    # several single keys with equal scores -> ordered by id
    ex = [actmap(["Z", "X", "C", "V"], 1.5), actmap(WASD, 1.5), actmap(LETTERS, 1.5)]
    ops_trig = trigmap(["Z", "X", "C", "V"], FIXED)
    ex += [actmap(["Z"], 1.51)]            # break the letters group
    for c in ["Z", "X", "C", "V"]:
        ex += [press(IOC[c], 2.4, 220), press(IOC[c], 1.2, 30)]
    return tune_base("tune_ties", ex, LETTERS, FIXED)


# ------------------------------------------------------------------ analytics cases
def analytics_cases():
    cases = []

    def add(fn, inp, out):
        cases.append({"fn": fn, "in": inp, "out": out})

    # peak_percentile
    hists = [[0] * 34, agg(hist={5: 10})["hist"], agg(hist={0: 1, 33: 1})["hist"],
             agg(hist={3: 7, 4: 3, 12: 100, 30: 1})["hist"], agg(hist={12: 80, 24: 240})["hist"]]
    for h in hists:
        for q in (0.0, 0.1, 0.5, 0.9, 1.0):
            add("peak_percentile", {"hist": h, "q": q}, telemetry.peak_percentile(h, q))
    # avg_peak_mm
    for h in hists:
        add("avg_peak_mm", {"hist": h}, analytics.avg_peak_mm(h))
    # key_summary
    for a in [agg(), agg(presses=10, shallow=3, barely=2, bottom=4, unrated=10, ttp=1234, hist={5: 13}),
              agg(presses=7, shallow=0, barely=3, bottom=0, unrated=2, ttp=100, hist={5: 7}),
              agg(presses=0, shallow=5, hist={2: 5}),
              agg(presses=3, unrated=9, ttp=1, hist={9: 3}),
              agg(presses=333, shallow=1, barely=111, bottom=222, ttp=99999, hist={20: 334})]:
        add("key_summary", {"agg": a}, analytics.key_summary(a))
    # key_label
    for c in ["Escape", "Minus", "Equal", "Lbr", "Rbr", "Bsl", "Caps", "Semi", "Quot", "Comma",
              "Dot", "Slash", "LShift", "RShift", "LCtrl", "RCtrl", "LAlt", "RAlt", "LWin",
              "Q", "Space", "Fn", "Menu", "weird"]:
        add("key_label", {"code": c}, analytics.key_label(c))
    # trig_norm
    for t in [None, [], [0, None, None], [0, 0.5, 0.6], [12, 0.1, 0.2], [13, 0.3, 0.4]]:
        r = analytics.trig_norm(tuple(t) if t is not None else None)
        add("trig_norm", {"t": t}, list(r) if r else None)
    # evaluate edges
    def ev(name, a, act_raw, deeper_ok):
        add("evaluate", {"agg": a, "act_raw": act_raw, "deeper_ok": deeper_ok,
                         "name": name}, analytics.evaluate(a, act_raw, deeper_ok))

    deep = {24: 1}
    ev("rated 199", agg(presses=199, hist={24: 199}), 150, True)
    ev("rated 200 quiet", agg(presses=200, hist={24: 200}), 150, True)
    ev("shallow exactly 5%", agg(presses=190, shallow=10, hist={24: 190, 12: 10}), 150, True)
    ev("shallow just over 5%", agg(presses=190, shallow=11, hist={24: 190, 12: 11}), 150, True)
    ev("barely exactly 15%", agg(presses=200, barely=30, hist={15: 200}), 150, True)
    ev("barely just over 15%", agg(presses=200, barely=31, hist={15: 200}), 150, True)
    ev("barely exactly 25%", agg(presses=200, barely=50, hist={15: 200}), 150, True)
    ev("barely just over 25%", agg(presses=200, barely=51, hist={15: 200}), 150, True)
    ev("barely but deeper not ok", agg(presses=200, barely=90, hist={15: 200}), 150, False)
    ev("deeper cap 335", agg(presses=200, barely=60, hist={33: 200}), 335, True)
    ev("deeper at max 340", agg(presses=200, barely=60, hist={33: 200}), 340, True)
    ev("deeper strong 330", agg(presses=200, barely=90, hist={33: 200}), 330, True)
    ev("deeper below floor 20", agg(presses=200, barely=90, hist={1: 200}), 20, True)
    ev("mixed", agg(presses=200, shallow=40, barely=60, hist={15: 160, 5: 40}), 150, True)
    ev("shallow + barely, deeper not ok", agg(presses=200, shallow=40, barely=60,
                                              hist={15: 160, 5: 40}), 150, False)
    for act_raw in (30, 31, 33, 34, 35, 36, 40, 8, 5, 340, 345):
        ev(f"floor act {act_raw}", agg(presses=250, shallow=40, hist={0: 40, 1: 250}),
           act_raw, False)
    ev("p10 none", agg(presses=250, shallow=20), 150, False)
    ev("p10 high", agg(presses=250, shallow=40, hist={30: 250, 20: 40}), 150, False)
    ev("p10 low", agg(presses=250, shallow=100, hist={5: 100, 6: 150}), 150, False)
    ev("unrated reduce", agg(presses=300, unrated=150, shallow=50, hist={20: 300}), 150, True)
    ev("negative rated", agg(presses=10, unrated=50), 150, True)
    ev("odd act", agg(presses=300, shallow=100, hist={9: 100, 14: 300}), 143, False)
    ev("odd act 2", agg(presses=300, shallow=100, hist={9: 100, 14: 300}), 177, False)
    ev("grid rounding", agg(presses=400, shallow=50, hist={11: 50, 12: 3, 13: 397}), 168, False)

    # merge_days / rated_at / summarize
    days = [
        [[14, None, agg(presses=3, unrated=3, hist={5: 3})],
         [14, 150, agg(presses=5, shallow=1, barely=2, hist={15: 5, 12: 1})],
         [14, 120, agg(presses=2, hist={20: 2})], [15, 150, agg(presses=4, hist={22: 4})]],
        [[14, 150, agg(presses=6, bottom=1, hist={33: 6})], [99, None, agg()]],
        [],
    ]
    bm = [mk_bucket_map(d) for d in days]
    add("merge_days", {"days": days},
        {str(i): a for i, a in analytics.merge_days(bm).items()})
    for act_map in ({14: 150}, {14: 150, 15: 150}, {14: 120, 15: 999}, {}):
        add("rated_at", {"days": days, "act": {str(i): v for i, v in act_map.items()}},
            {str(i): a for i, a in analytics.rated_at(bm, act_map).items()})
    base = "2026-12-13"
    many = []
    for k in range(20):
        items = []
        if k % 3 != 2:
            items.append([14, 150 if k % 2 else None,
                          agg(presses=3 + k, shallow=k % 4, bottom=k % 2, unrated=0 if k % 2 else 3 + k,
                              ttp=100 + k, hist={15: 3 + k, 8: k % 4})])
        if k % 5 == 0:
            items.append([IOC["W"], None, agg(presses=40 + k, hist={20: 40 + k})])
        if k == 7:
            items.append([200, None, agg(presses=2, hist={3: 2})])       # unknown code
            items.append([IOC["Q"], 150, agg()])                          # empty -> skipped
        many.append([dstr(base, k), items])
    for dd in (1, 3, 14, 20):
        db = [(d, mk_bucket_map(it)) for d, it in many]
        add("summarize", {"day_buckets": many, "days": dd,
                          "code_of": {str(i): c for i, c in km.code_of_index.items()}},
            analytics.summarize(db, CODE_OF, dd))
    # suggest (real key map)
    def sug(name, rated, act_map, trig_map, ioc=IOC):
        add("suggest", {"name": name,
                        "rated": {str(i): a for i, a in rated.items()},
                        "act": {str(i): v for i, v in act_map.items()},
                        "trig": {str(i): list(v) for i, v in trig_map.items()},
                        "index_of_code": ioc},
            analytics.suggest(rated, act_map, {i: tuple(v) for i, v in trig_map.items()}, ioc))

    wasd = [IOC[c] for c in WASD]
    sug("wasd shallow group",
        {i: agg(presses=60, shallow=20, hist={24: 60, 12: 20}) for i in wasd},
        {i: 150 for i in wasd}, {i: [0, None, None] for i in wasd})
    sug("wasd mixed trig forms",
        {i: agg(presses=60, shallow=20, hist={24: 60, 12: 20}) for i in wasd},
        {i: 150 for i in wasd}, {i: ([0, 0.0, 0.0] if n % 2 else [0, None, None])
                                 for n, i in enumerate(wasd)})
    sug("wasd diff act", {i: agg(presses=300, shallow=30, hist={24: 300, 12: 30}) for i in wasd},
        {i: 150 + (5 if n == 0 else 0) for n, i in enumerate(wasd)},
        {i: [0, None, None] for i in wasd})
    sug("wasd not ready", {i: agg(presses=300, shallow=30, hist={24: 300, 12: 30}) for i in wasd},
        {i: 150 for i in wasd[:3]}, {i: [0, None, None] for i in wasd})
    sug("wasd no trig", {i: agg(presses=300, shallow=30, hist={24: 300, 12: 30}) for i in wasd},
        {i: 150 for i in wasd}, {i: [0, None, None] for i in wasd[:3]})
    lets = [IOC[c] for c in LETTERS]
    sug("letters deeper",
        {i: agg(presses=30, barely=15, hist={15: 30}) for i in lets},
        {i: 150 for i in lets}, {i: [13, 0.2, 0.25] for i in lets})
    sug("letters mixed",
        {i: agg(presses=30, shallow=5, barely=15, hist={15: 30, 5: 5}) for i in lets},
        {i: 150 for i in lets}, {i: [0, None, None] for i in lets})
    sug("letters floor",
        {i: agg(presses=30, shallow=5, hist={5: 35}) for i in lets},
        {i: 30 for i in lets}, {i: [0, None, None] for i in lets})
    sug("letters data note",
        {i: agg(presses=3, shallow=0, hist={5: 3}) for i in lets},
        {i: 150 for i in lets}, {i: [0, None, None] for i in lets})
    sug("no data at all", {}, {i: 150 for i in lets}, {i: [0, None, None] for i in lets})
    sug("single keys",
        {IOC["Q"]: agg(presses=300, barely=100, hist={15: 300}),
         IOC["E"]: agg(presses=300, shallow=50, hist={24: 300, 12: 50}),
         IOC["R"]: agg(presses=300, shallow=50, hist={24: 300, 12: 50}),
         IOC["Space"]: agg(presses=300, barely=200, hist={15: 300}),
         IOC["W"]: agg(presses=300, barely=200, hist={15: 300})},
        {IOC["Q"]: 150, IOC["E"]: 150, IOC["R"]: 150, IOC["Space"]: 150, IOC["W"]: 150},
        {IOC[c]: [12, 0.1, 0.1] for c in ["Q", "E", "R", "Space", "W"]})
    # a tiny custom key map: Menu missing, codes unknown to the groups
    small = {"W": 1, "A": 2, "S": 3, "D": 4, "Q": 5, "Space": 6, "F5": 7}
    sug("small map",
        {1: agg(presses=300, shallow=40, hist={24: 300, 12: 40}), 2: agg(), 3: agg(), 4: agg(),
         5: agg(presses=300, barely=100, hist={15: 300}),
         7: agg(presses=300, shallow=40, hist={24: 300, 12: 40})},
        {i: 150 for i in range(1, 8)}, {i: [0, None, None] for i in range(1, 8)}, small)
    sug("float rt", {1: agg(presses=300, shallow=40, hist={24: 300, 12: 40})},
        {1: 150}, {1: [13, 0.35, 0.1]}, {"F5": 1})
    return cases


def main():
    scenarios = [sc_basic(), sc_multiday(), sc_games(), sc_legacy_files(), sc_prune(), sc_clear(),
                 sc_tune_wasd_shallow(), sc_tune_letters_deeper(), sc_tune_letters_split(),
                 sc_tune_mixed_floor_data(), sc_tune_trig_mismatch_notready(),
                 sc_tune_window_and_old_act(), sc_tune_ties()]
    out_scen = []
    for s in scenarios:
        r = s.run()
        r.pop("start", None)
        r["start"] = TODAY0
        out_scen.append(r)
    out = {
        "source": "telemetry.Telemetry + analytics + app_web bridge logic (python reference)",
        "today": TODAY0,
        "code_of_index": {str(i): c for i, c in sorted(km.code_of_index.items())},
        "index_of_code": dict(sorted(IOC.items())),
        "scenarios": out_scen,
        "analytics_cases": analytics_cases(),
    }
    path = os.path.join(ROOT, "rust", "aether-stats", "tests", "golden", "stats.json")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        json.dump(out, f, indent=None, sort_keys=True, separators=(",", ":"))
        f.write("\n")
    n_ops = sum(len(s["ops"]) for s in out_scen)
    n_exp = sum(len(s["expect"]) for s in out_scen)
    print(f"wrote {len(out_scen)} scenarios ({n_ops} ops, {n_exp} expectations), "
          f"{len(out['analytics_cases'])} analytics cases to {os.path.relpath(path, ROOT)}")


if __name__ == "__main__":
    main()
