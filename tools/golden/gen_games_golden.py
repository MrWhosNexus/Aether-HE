"""Golden games/autostart data for rust/aether-games: what the Python reference
(games.py, the autostart methods of app_web.py, the start-hidden rules of tray.py)
produces for scripted cases. Reference only: no HID, no network, no real registry,
no process enumeration (every process list / scan / fetch / winreg is injected).

app_web.py cannot be imported without `hid`, so the autostart methods are compiled
straight from its source (ast) and run against a fake `winreg` module.

Run (from the repo root, with HOME/USERPROFILE/LOCALAPPDATA/APPDATA pointed into a
scratch folder):  python tools/golden/gen_games_golden.py
Writes rust/aether-games/tests/golden/games.json
"""
import ast
import copy
import json
import os
import random
import shutil
import sys
import tempfile
import types

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
import games  # noqa: E402
import tray  # noqa: E402

OUT = os.path.join(ROOT, "rust", "aether-games", "tests", "golden", "games.json")


def jv(x):
    """Round-trip through JSON so tuples/sets/int keys look like the file."""
    return json.loads(json.dumps(x, sort_keys=True))


def attempt(fn):
    """{"ok": value} or {"error": msg, "kind": "value"|"type"|"other", "json": bool}."""
    try:
        return {"ok": jv(fn())}
    except ValueError as e:
        return {"error": str(e), "kind": "value", "json": isinstance(e, json.JSONDecodeError)}
    except TypeError as e:
        return {"error": str(e), "kind": "type", "json": False}


# ---------------------------------------------------------------- normalisers
def norm_cases():
    strs = ["C:\\Games\\Foo\\FOO.exe", ">Game.EXE", "a/../b/./c", "", " ", "  >  ", "x" * 260, "x" * 261,
            "a\x01b", "tab\there", "D:", "d:\\", "ab:\\c", "\\\\server\\share\\game.exe",
            "/usr/bin/Game", "//a//b//", "..", ".", "A/B/C/D/E/F/G/H/I.exe", " >>x.exe ",
            "\u00c4rger\\\u00dcber.exe", "İstanbul.exe", "ΑΣ.exe", "name.exe\n", "\x7f"]
    out = []
    for s in strs:
        out.append({"fn": "norm_exe", "in": s, "out": games.norm_exe(s)})
        for k in (1, 2, 3):
            out.append({"fn": "exe_suffix", "in": [s, k], "out": games.exe_suffix(s, k)})
    for v in [None, 5, True, [], {}, ["a"], 1.5]:
        out.append({"fn": "norm_exe", "in": v, "out": games.norm_exe(v)})
    names = ["  Halo  ", "a\x00b", "\x01\x02", "x" * 64, "x" * 65, " " + "y" * 70, "é" * 70, "tab\tname",
             "\u200bzero", "  \u00a0nbsp\u00a0 ", "\n", "", "a\x7fb", "\u2028sep\u2028"]
    for s in names:
        out.append({"fn": "clean_name", "in": s, "out": games.clean_name(s)})
    for v in [None, 5, ["x"], True]:
        out.append({"fn": "clean_name", "in": v, "out": games.clean_name(v)})
    for s in ["1", "123456789012345678901234", "1234567890123456789012345", "", "12a", "123\n", "12\n\n", " 12", "٣"]:
        out.append({"fn": "id_ok", "in": s, "out": bool(games._ID_RE.match(s))})
    for s in ["a", "A_b-9", "x" * 64, "x" * 65, "", "a b", "p\n", "é"]:
        out.append({"fn": "profile_ok", "in": s, "out": bool(games._PROFILE_RE.match(s))})
    return out


# ---------------------------------------------------------------- detectable list
def exe(name, os_="win32", launcher=None):
    d = {"os": os_, "name": name}
    if launcher is not None:
        d["is_launcher"] = launcher
    return d


def discord_list():
    many = [exe(f"pack/game{i}.exe") for i in range(40)] + [exe("pack/game0.exe")]
    return [
        {"id": "100", "name": "Alpha Shooter", "executables": [
            exe("alpha/bin/alpha.exe"), exe(">alpha_launcher.exe", launcher=True), exe("alpha", "linux"),
            exe("Alpha.exe"), exe("alpha/bin/alpha.exe"), exe("a\x01.exe")]},
        {"id": "200", "name": "Beta Racer", "executables": [exe(">beta.exe")]},
        {"id": "300", "name": "Generic Only", "executables": [exe("java.exe"), exe("game.exe"), exe("AetherHE.exe")]},
        {"id": "400", "name": "Dup Of Alpha", "executables": [exe("alpha.exe"), exe("dup/dup.exe")]},
        {"id": 500, "name": "Gamma", "executables": [exe("Gamma/Gamma.exe"), exe("setup.exe")]},
        {"id": "abc", "name": "Bad Id", "executables": [exe("bad.exe")]},
        {"id": "200", "name": "Beta Again", "executables": [exe("beta2.exe")]},
        {"id": "600", "name": "\x00\x01", "executables": [exe("noname.exe")]},
        {"id": "700", "name": "  Delta\x00 Name  ", "executables": [exe("delta.exe", launcher="yes")]},
        {"id": "800", "name": "No Exes", "executables": []},
        {"id": "801", "name": "Exes Not List", "executables": "x.exe"},
        {"id": "802", "name": "Only Linux", "executables": [exe("lin", "linux"), exe("mac", "darwin")]},
        {"id": "900", "name": "Many", "executables": many},
        {"id": "901", "name": "Deep", "executables": [exe("a/b/c/d/e/f/g/h/i.exe"), exe("a/b/c/d/e/f/g/h.exe")]},
        {"id": "902", "name": "Ids As Big Int", "executables": [exe("big.exe")]},
        {"id": 12345678901234567890, "name": "Huge Int Id", "executables": [exe("huge.exe")]},
        {"id": True, "name": "Bool Id", "executables": [exe("boolid.exe")]},
        {"id": 1.5, "name": "Float Id", "executables": [exe("floatid.exe")]},
        {"id": "903", "name": "Mixed Case", "executables": [exe("MixedCase/Run.EXE"), exe("C:\\Prog Files\\X\\Y.exe")]},
        {"id": "904", "executables": [exe("noname2.exe")]},
        {"id": "905", "name": 5, "executables": [exe("numname.exe")]},
        {"id": "906", "name": "Exe Not Dict", "executables": ["x.exe", None, 5, exe("fine.exe")]},
        {"id": "907", "name": "Exe Name Not Str", "executables": [{"os": "win32", "name": 5}, exe("ok7.exe")]},
        "not a dict", 5, None, [],
    ]


def detectable_cases():
    cases = []
    lst = discord_list()
    inputs = [json.dumps(lst), json.dumps(lst[:1]), "[]", "{}", "5", "null", "[1,2,3]",
              json.dumps([{"id": "1", "name": "x", "executables": [exe("lin", "linux")]}]), "not json", "",
              '[{"id": "1", "name": "n", "executables": [{"os": "win32", "name": "a.exe"}]}] trailing']
    for text in inputs:
        r = attempt(lambda t=text: games.parse_detectable(t))
        cases.append({"fn": "parse_detectable", "in": text, "out": r})
    return cases


def cache_cases():
    good_games = [{"id": "100", "name": "Alpha", "exes": ["alpha.exe", "a/b/alpha.exe", "Bad\x01", 5]},
                  {"id": "100", "name": "Dup", "exes": ["x.exe"]},
                  {"id": "bad", "name": "BadId", "exes": ["x.exe"]},
                  {"id": "101", "name": "", "exes": ["x.exe"]},
                  {"id": "102", "name": "NoExes", "exes": []},
                  {"id": "103", "name": "ExesNone", "exes": None},
                  {"id": "104", "name": "ExesAbsent"},
                  {"id": "105", "name": "ExesStr", "exes": "ab"},
                  {"id": "106", "name": "Deep", "exes": ["a/b/c/d/e/f/g/h/i.exe", "ok.exe"]},
                  {"id": "107", "name": "Many", "exes": [f"p/g{i}.exe" for i in range(40)]},
                  {"id": "108", "name": "ExesDict", "exes": {"k.exe": 1}},
                  {"id": 109, "name": "IntId", "exes": ["x.exe"]},
                  "junk", None]
    objs = [
        {"version": 1, "fetched": 1700000000.5, "games": good_games},
        {"version": 1.0, "fetched": 5, "games": []},
        {"version": True, "fetched": 0, "games": []},
        {"version": 2, "fetched": 5, "games": []},
        {"fetched": 5, "games": []},
        [1, 2], "x", None,
        {"version": 1, "fetched": -1, "games": []},
        {"version": 1, "fetched": True, "games": []},
        {"version": 1, "fetched": "5", "games": []},
        {"version": 1, "games": []},
        {"version": 1, "fetched": 5, "games": "x"},
        {"version": 1, "fetched": 5},
        {"version": 1, "fetched": 5, "games": [{"id": "1", "name": "n", "exes": 5}]},
        {"version": 1, "fetched": 5, "games": [{"id": "1", "name": "n", "exes": True}]},
        {"version": 1, "fetched": 5, "games": [{"id": "1", "name": "n", "exes": 0}]},
    ]
    cases = []
    for o in objs:
        def run(o=o):
            g, f = games.parse_cache(o)
            return {"games": g, "fetched": f}
        cases.append({"fn": "parse_cache", "in": o, "out": attempt(run)})
    return cases


# ---------------------------------------------------------------- index / scan
def build_index(game_list_text=None, extra=None):
    g = games.parse_detectable(game_list_text or json.dumps(discord_list()))
    return games.DetectableIndex(g, extra or []), g


PATHS = ["C:\\Games\\Alpha\\bin\\alpha.exe", "D:\\other\\alpha.exe", "alpha.exe", "Alpha.EXE",
         "C:\\x\\alpha\\bin\\Alpha.exe", "bin\\alpha.exe", "C:\\Games\\Beta\\beta.exe", "beta.exe",
         "C:\\gamma\\gamma\\gamma.exe", "gamma.exe", "x\\gamma\\Gamma.exe", "java.exe", "game.exe", "aetherhe.exe",
         "setup.exe", "dup/dup.exe", "z\\dup\\dup.exe", "dup.exe", "delta.exe", "pack\\game3.exe", "game3.exe",
         "pack/game39.exe", "pack/game0.exe", "a/b/c/d/e/f/g/h.exe", "x/y/a/b/c/d/e/f/g/h.exe",
         "mixedcase\\run.exe", "run.exe", "y.exe", "prog files\\x\\y.exe", "huge.exe", "big.exe", "nothing.exe",
         "", "\x01", "alpha\\bin\\alpha.exe", "ALPHA/BIN/ALPHA.EXE", "my1/my2/my.exe", "x/my2/my.exe", "my.exe",
         "other/my.exe"]


def index_cases():
    out = []
    extras_sets = [
        [],
        [{"id": "custom:my2/my.exe", "name": "My Game", "exes": ["my2/my.exe"]},
         {"id": "100", "name": "Alpha Mapped", "exes": ["alpha.exe", "extra/alpha2.exe"]},
         {"id": "custom:java.exe", "name": "Java Game", "exes": ["java.exe"]},
         {"id": "999", "name": "Overrider", "exes": ["beta.exe", "my.exe"]}],
    ]
    for ex in extras_sets:
        ix, g = build_index(extra=ex)
        ids = sorted({x["id"] for x in g} | {e["id"] for e in ex})
        out.append({
            "games": g, "extra": ex, "paths": PATHS,
            "match": [ix.match(p) for p in PATHS],
            "could": {b: ix.could_match(b) for b in ["alpha.exe", "ALPHA.EXE", "beta.exe", "java.exe", "my.exe",
                                                      "nothing.exe", "game0.exe", "Run.EXE"]},
            "basenames": sorted(ix.basenames), "max_segments": ix.max_segments, "len": len(ix),
            "names": {i: ix.name_of(i) for i in ids + ["nope"]},
            "exes": {i: ix.exes_of(i) for i in ids + ["nope"]},
        })
    return out


def scan_cases():
    out = []
    ex = [{"id": "custom:my2/my.exe", "name": "My Game", "exes": ["my2/my.exe"]}]
    ix, g = build_index(extra=ex)
    specs = [
        {"procs": [(10, "alpha.exe"), (11, "beta.exe"), (12, "chrome.exe"), (13, "my.exe"), (14, "Alpha.EXE")],
         "paths": {10: "C:\\Games\\Alpha\\bin\\alpha.exe", 11: None, 13: "D:\\my1\\my2\\my.exe", 14: ""}, "fg": 11},
        {"procs": [(1, "alpha.exe"), (2, "alpha.exe")], "paths": {1: "C:\\a\\alpha.exe", 2: "C:\\b\\other.exe"}, "fg": 2},
        {"procs": [(1, "my.exe")], "paths": {1: "D:\\other\\my.exe"}, "fg": 1},
        {"procs": [(1, "my.exe")], "paths": {1: None}, "fg": None},
        {"procs": [], "paths": {}, "fg": 5},
        {"procs": [(5, "beta.exe"), (6, "gamma.exe")], "paths": {5: "beta.exe", 6: "gamma.exe"}, "fg": 6},
        {"procs": [(5, "java.exe"), (6, "game.exe")], "paths": {5: "java.exe", 6: "x\\game.exe"}, "fg": 5},
    ]
    for s in specs:
        paths = {int(k): v for k, v in s["paths"].items()}
        running, fg = games.scan(ix, procs=lambda s=s: s["procs"], path_of=lambda pid, p=paths: p.get(pid),
                                 fg=lambda s=s: s["fg"])
        out.append({"extra": ex, "procs": s["procs"], "paths": s["paths"], "fg": s["fg"],
                    "running": sorted(running), "fg_game": fg})
    return out


def programs_cases():
    out = []
    ex = [{"id": "custom:my2/my.exe", "name": "My Game", "exes": ["my2/my.exe"]}]
    ix, g = build_index(extra=ex)
    procs = [(1, "a.exe"), (2, "b.exe"), (3, "c.exe"), (4, "d.exe"), (5, "e.exe"), (6, "f.exe"), (7, "g.exe"),
             (8, "h.exe"), (9, "i.exe"), (10, "j.exe"), (11, "k.exe")]
    paths = {1: "C:\\Windows\\System32\\svchost.exe", 2: "C:\\Games\\Alpha\\bin\\alpha.exe", 3: "D:\\my1\\my2\\my.exe",
             4: "C:\\Tools\\Zed\\zed.exe", 5: "C:\\Tools\\Zed\\zed.exe", 6: "C:\\Other\\Zed\\zed.exe",
             7: None, 8: "C:\\Tools\\readme.txt", 9: "C:\\Aether\\AetherHE.exe", 10: "C:\\Tools\\abc.exe",
             11: "E:\\Beta\\beta.exe"}
    for root, own, limit in [("C:\\Windows", 9, 200), (None, 9, 200), ("D:\\WinNT", 0, 200), ("C:\\Windows", 9, 2),
                             ("", 2, 200)]:
        if root is None:
            os.environ.pop("SystemRoot", None)
        else:
            os.environ["SystemRoot"] = root
        rows = games.running_programs(ix, procs=lambda: procs, path_of=lambda pid: paths.get(pid), limit=limit,
                                      own_pid=own)
        out.append({"extra": ex, "procs": procs, "paths": {str(k): v for k, v in paths.items()},
                    "system_root": root, "own": own, "limit": limit, "rows": rows})
    return out


# ---------------------------------------------------------------- switcher
def snap(sw):
    return {"current": sw.current, "current_profile": sw.current_profile, "session": sw.session,
            "prev_profile": sw.prev_profile, "overridden": sw.overridden, "seq": sw.seq,
            "last": sw.last}


def run_switcher(ops, debounce=5.0):
    sw = games.GameSwitcher(debounce)
    out = []
    for op in ops:
        r = None
        if op["op"] == "step":
            r = sw.step(op["now"], set(op["running"]), op["fg"], op["mapping"], op["auto"], op["active"],
                        op.get("names"))
        elif op["op"] == "note":
            sw.note_active(op["active"], op["seq"])
        elif op["op"] == "reset":
            sw.reset()
        out.append({"r": r, "state": snap(sw)})
    return {"debounce": debounce, "ops": ops, "out": jv(out)}


def step(now, running, fg=None, mapping=None, auto=True, active="main", names=None):
    return {"op": "step", "now": now, "running": running, "fg": fg,
            "mapping": {"1": "fps", "2": "race"} if mapping is None else mapping, "auto": auto,
            "active": active, "names": names if names is not None else {"1": "Game One", "2": "Game Two", "3": None}}


def switcher_scripts():
    scripts = []
    # crafted: debounce edge, alt-tab, revert, manual override, takeover, auto off, reset
    s = [step(0, ["1"], "1"), step(4.999, ["1"], "1"), step(5.0, ["1"], "1"), step(6, ["1"], None),
         step(7, [], None), step(11.9, [], None), step(12.0, [], None), step(13, [], None)]
    scripts.append(s)
    s = [step(0, ["1"], "1"), step(5, ["1"], "1"), {"op": "note", "active": "fps", "seq": 1},
         {"op": "note", "active": "other", "seq": 0}, {"op": "note", "active": "other", "seq": 1},
         step(6, ["1"], "1", active="other"), step(7, [], None, active="other"), step(13, [], None, active="other")]
    scripts.append(s)
    s = [step(0, ["1", "2"], "1"), step(5, ["1", "2"], "1"), step(6, ["1", "2"], "2"), step(11, ["1", "2"], "2"),
         step(12, ["1", "2"], None), step(20, ["1"], None), step(26, ["1"], None), step(27, [], None),
         step(40, [], None)]
    scripts.append(s)
    s = [step(0, ["1"], "1", auto=False), step(6, ["1"], "1", auto=False), step(7, ["1"], "1", auto=True),
         step(13, [], None), step(20, [], None), {"op": "reset"}, step(21, ["2"], "2"), step(27, ["2"], "2"),
         {"op": "reset"}, step(28, ["2"], "2"), step(34, ["2"], "2"), step(35, [], None), step(41, [], None)]
    scripts.append(s)
    s = [step(0, ["3"], "3"), step(6, ["3"], "3"), step(0, ["1"], "1", mapping={"1": ""}),
         step(7, ["1"], "1", mapping={"1": None})]
    scripts.append(s)
    s = [step(0, ["1"], "1", active=None), step(5, ["1"], "1", active=None), step(6, [], None, active="fps"),
         step(12, [], None, active="fps")]
    scripts.append(s)
    # random scripts
    for seed in range(8):
        rng = random.Random(seed)
        now = 0.0
        ops = []
        auto = True
        mapping_pool = [{"1": "fps", "2": "race", "3": "rpg"}, {"1": "fps", "2": "race"}, {"1": "fps"}, {}]
        mapping = mapping_pool[0]
        active = "main"
        for _ in range(260):
            r = rng.random()
            if r < 0.08:
                ops.append({"op": "note", "active": rng.choice(["main", "fps", "race", "rpg", None]),
                            "seq": rng.choice([-1, 0, 1, 2, 3, 5, 8, 13])})
                continue
            if r < 0.10:
                ops.append({"op": "reset"})
                continue
            now += rng.choice([0.5, 1.0, 1.0, 2.5, 3.0, 3.0, 4.0, 5.0, 5.0, 6.0, 9.0])
            running = [g for g in ["1", "2", "3", "4"] if rng.random() < 0.45]
            fg = rng.choice(running + [None, "9"]) if running else rng.choice([None, "9"])
            if rng.random() < 0.05:
                auto = not auto
            if rng.random() < 0.05:
                mapping = rng.choice(mapping_pool)
            if rng.random() < 0.1:
                active = rng.choice(["main", "fps", "race", "rpg", None])
            ops.append(step(round(now, 3), running, fg, mapping, auto, active,
                            {"1": "One", "2": "Two", "3": None, "4": "Four"}))
        scripts.append(ops)
    return [run_switcher(ops) for ops in scripts] + [run_switcher(scripts[2], 0.0), run_switcher(scripts[2], 1.5)]


# ---------------------------------------------------------------- store + service
class Fetch:
    def __init__(self):
        self.plan, self.calls = [], 0

    def __call__(self, url, max_bytes):
        assert url == games.DETECTABLE_URL and max_bytes == games.MAX_DETECTABLE_BYTES, (url, max_bytes)
        self.calls += 1
        item = self.plan.pop(0)
        if "err" in item:
            raise ValueError(item["err"])
        return item["ok"].encode("utf-8")


class Settings:
    def __init__(self, initial):
        self.data = copy.deepcopy(initial)
        self.fail = None
        self.writes = []

    def read(self):
        return copy.deepcopy(self.data)

    def write(self, partial):
        if self.fail:
            return {"ok": False, "error": self.fail}
        self.writes.append(copy.deepcopy(partial))
        self.data.update(copy.deepcopy(partial))
        return {"ok": True}


def cache_file_text(root):
    p = os.path.join(root, "games", "detectable.json")
    if os.path.exists(p):
        with open(p, "r", encoding="utf-8") as f:
            return f.read()
    return None


def run_service(name, spec):
    d = tempfile.mkdtemp(prefix="aether-games-golden-")
    os.makedirs(os.path.join(d, "games"), exist_ok=True)
    if spec.get("cache_text") is not None:
        with open(os.path.join(d, "games", "detectable.json"), "w", encoding="utf-8") as f:
            f.write(spec["cache_text"])
    S = types.SimpleNamespace(epoch=spec.get("epoch", 1700000000.0), mono=0.0, scan=([], None), programs=[])
    fetch = Fetch()
    st = Settings(spec.get("settings") or {})
    store = games.DetectableStore(os.path.join(d, "games"), fetcher=fetch, clock=lambda: S.epoch)
    log = []
    svc = games.GameService(
        d, st.read, st.write, platform=spec.get("platform", "win32"), store=store,
        scanner=lambda ix: (set(S.scan[0]), S.scan[1]),
        programs=lambda ix: copy.deepcopy(S.programs), clock=lambda: S.mono)
    svc.on_detected = lambda n: log.append(["detected", n])
    svc.on_foreground = lambda n: log.append(["foreground", n])
    out = []
    for op in spec["ops"]:
        k = op["op"]
        r = None
        try:
            if k == "set_profile":
                r = svc.set_profile(op["game"], op.get("profile"))
            elif k == "add_custom":
                r = svc.add_custom(op["exe"], op.get("name"))
            elif k == "set_auto":
                r = svc.set_auto(op["on"])
            elif k == "sync":
                r = svc.sync(op["state"])
            elif k == "scan":
                S.scan = (op["running"], op["fg"])
            elif k == "programs":
                S.programs = op["rows"]
            elif k == "epoch":
                S.epoch = op["value"]
            elif k == "settings_fail":
                st.fail = op["msg"]
            elif k == "fetch_plan":
                fetch.plan = list(op["plan"])
            elif k == "tick":
                S.mono = op["now"]
                r = svc.tick()
            elif k == "refresh":
                r = svc.refresh_detectable()
            elif k == "running":
                r = svc.running()
            elif k == "status":
                pass
            elif k == "should_refresh":
                r = {"stale": store.is_stale(), "should": store.should_refresh()}
            else:
                raise SystemExit(f"unknown op {k}")
            res = {"r": r}
        except Exception as e:  # the bridge turns it into {"ok": False, "error": str(e)}
            res = {"error": str(e)}
        res["status"] = svc.status()
        res["log"] = list(log)
        res["settings_games"] = st.data.get("games")
        res["cache"] = cache_file_text(d)
        res["fetch_calls"] = fetch.calls
        log.clear()
        out.append(res)
    shutil.rmtree(d, ignore_errors=True)
    return {"name": name, "spec": spec, "out": jv(out)}


def cache_text_for(game_list, fetched=1699990000.5):
    g = games.parse_detectable(json.dumps(game_list))
    return json.dumps({"version": 1, "fetched": fetched, "source": games.DETECTABLE_URL, "games": g},
                      separators=(",", ":"))


def service_scenarios():
    dl = discord_list()
    cache = cache_text_for(dl)
    profiles = {"profiles": [{"id": "main", "name": "Main"}, {"id": "fps", "name": "FPS \x00Pro"},
                             {"id": "race", "name": ""}, {"id": "bad id", "name": "x"}, 5, None],
                "activeProfile": "main", "handledSeq": 0}
    sc = []
    sc.append(("mapping", {
        "cache_text": cache,
        "settings": {"activeProfile": "main"},
        "ops": [
            {"op": "status"},
            {"op": "set_profile", "game": "100", "profile": "fps"},      # before sync: any valid id
            {"op": "sync", "state": profiles},
            {"op": "set_profile", "game": "200", "profile": "race"},
            {"op": "set_profile", "game": "200", "profile": "zzz"},      # unknown profile
            {"op": "set_profile", "game": "200", "profile": "bad id"},
            {"op": "set_profile", "game": "200", "profile": 5},
            {"op": "set_profile", "game": "", "profile": "fps"},
            {"op": "set_profile", "game": 5, "profile": "fps"},
            {"op": "set_profile", "game": "custom:x.exe", "profile": "fps"},
            {"op": "set_profile", "game": "12345", "profile": "fps"},
            {"op": "set_profile", "game": "300", "profile": "fps"},       # no kept exes -> unknown
            {"op": "add_custom", "exe": "D:\\Games\\Foo\\Foo.exe", "name": "Foo Game"},
            {"op": "add_custom", "exe": "D:\\Games\\Foo\\Foo.exe", "name": "  \x00 "},
            {"op": "add_custom", "exe": "D:\\Games\\Foo\\Foo.exe"},
            {"op": "add_custom", "exe": "readme.txt"},
            {"op": "add_custom", "exe": 5},
            {"op": "add_custom", "exe": ""},
            {"op": "add_custom", "exe": "solo.exe", "name": 5},
            {"op": "set_profile", "game": "custom:games/foo/foo.exe".replace("games/foo/foo.exe", "foo/foo.exe"),
             "profile": "main"},
            {"op": "set_profile", "game": "custom:foo/foo.exe", "profile": None},     # unmap removes
            {"op": "set_profile", "game": "100", "profile": None},
            {"op": "set_auto", "on": False}, {"op": "set_auto", "on": True}, {"op": "set_auto", "on": 0},
            {"op": "settings_fail", "msg": "disk full"},
            {"op": "set_profile", "game": "500", "profile": "fps"},
            {"op": "set_auto", "on": True},
            {"op": "add_custom", "exe": "late.exe"},
            {"op": "settings_fail", "msg": None},
            {"op": "sync", "state": {"profiles": "abc", "activeProfile": "fps", "handledSeq": 1}},
            {"op": "sync", "state": {"profiles": {"a": 1}}},
            {"op": "sync", "state": {"profiles": 5}},
            {"op": "sync", "state": [1]},
            {"op": "sync", "state": {}},
            {"op": "sync", "state": {"activeProfile": "bad id", "handledSeq": True}},
            {"op": "status"},
        ]}))
    sc.append(("detection", {
        "cache_text": cache,
        "settings": {"activeProfile": "main", "games": {"autoSwitch": True, "map": {
            "100": {"name": "Alpha Shooter", "exes": ["alpha/bin/alpha.exe", "alpha.exe"], "profile": "fps", "custom": False},
            "200": {"name": "Beta Racer", "exes": ["beta.exe"], "profile": "race", "custom": False},
            "500": {"name": "Gamma", "exes": ["gamma/gamma.exe"], "profile": None, "custom": False},
            "custom:my2/my.exe": {"name": "My Game", "exes": ["my2/my.exe"], "profile": "main", "custom": True}}}},
        "ops": [
            {"op": "status"},
            {"op": "scan", "running": ["100"], "fg": "100"},
            {"op": "tick", "now": 0.0}, {"op": "tick", "now": 3.0}, {"op": "tick", "now": 5.0},
            {"op": "scan", "running": ["100", "200"], "fg": "200"},
            {"op": "tick", "now": 6.0}, {"op": "tick", "now": 12.0},
            {"op": "scan", "running": ["100", "200", "500", "custom:my2/my.exe"], "fg": "500"},
            {"op": "tick", "now": 13.0},
            {"op": "scan", "running": ["100", "200"], "fg": None},
            {"op": "tick", "now": 14.0}, {"op": "tick", "now": 20.0},
            {"op": "sync", "state": {"activeProfile": "other", "handledSeq": 3}},
            {"op": "scan", "running": [], "fg": None},
            {"op": "tick", "now": 21.0}, {"op": "tick", "now": 27.0}, {"op": "tick", "now": 28.0},
            {"op": "scan", "running": ["999", "424242"], "fg": "999"},
            {"op": "tick", "now": 29.0},
            {"op": "set_auto", "on": False},
            {"op": "scan", "running": ["200"], "fg": "200"},
            {"op": "tick", "now": 30.0}, {"op": "tick", "now": 40.0},
            {"op": "set_auto", "on": True},
            {"op": "tick", "now": 41.0}, {"op": "tick", "now": 47.0},
            {"op": "programs", "rows": [{"exe": "x/y.exe", "name": "Y", "gameId": None}]},
            {"op": "running"},
        ]}))
    sc.append(("refresh", {
        "settings": {},
        "epoch": 1700000000.0,
        "ops": [
            {"op": "should_refresh"},
            {"op": "refresh"},                                   # nothing planned -> exception path
            {"op": "fetch_plan", "plan": [{"err": "no network"}]},
            {"op": "refresh"},
            {"op": "should_refresh"},
            {"op": "fetch_plan", "plan": [{"ok": "[]"}]},
            {"op": "refresh"},
            {"op": "fetch_plan", "plan": [{"ok": json.dumps(dl)}]},
            {"op": "epoch", "value": 1700000100.25},
            {"op": "refresh"},
            {"op": "should_refresh"},
            {"op": "epoch", "value": 1700000100.25 + games.REFRESH_AFTER_S - 1},
            {"op": "should_refresh"},
            {"op": "epoch", "value": 1700000100.25 + games.REFRESH_AFTER_S},
            {"op": "should_refresh"},
            {"op": "fetch_plan", "plan": [{"err": "later failure"}]},
            {"op": "refresh"},
            {"op": "should_refresh"},
            {"op": "epoch", "value": 1700000100.25 + games.REFRESH_AFTER_S + games.RETRY_AFTER_S - 1},
            {"op": "should_refresh"},
            {"op": "epoch", "value": 1700000100.25 + games.REFRESH_AFTER_S + games.RETRY_AFTER_S},
            {"op": "should_refresh"},
            {"op": "set_profile", "game": "100", "profile": "fps"},
            {"op": "fetch_plan", "plan": [{"ok": json.dumps(dl[:1] + [{"id": "1000", "name": "K\u00e4se \u2603",
                                                                        "executables": [exe("k.exe")]}])}]},
            {"op": "refresh"},
            {"op": "status"},
        ]}))
    sc.append(("cache_load_bad", {"cache_text": "{broken", "settings": {}, "ops": [{"op": "status"}]}))
    sc.append(("cache_load_old", {"cache_text": json.dumps({"version": 9}), "settings": {}, "ops": [{"op": "status"}]}))
    sc.append(("cache_stale", {"cache_text": cache_text_for(dl, 1000000000.0), "settings": {},
                               "ops": [{"op": "should_refresh"}]}))
    sc.append(("not_windows", {"platform": "linux", "cache_text": cache, "settings": {"games": {"autoSwitch": True}},
                               "ops": [{"op": "status"}, {"op": "scan", "running": ["100"], "fg": "100"},
                                       {"op": "tick", "now": 1.0}, {"op": "tick", "now": 9.0}, {"op": "running"}]}))
    bad_settings = {"games": {"autoSwitch": "yes", "map": {
        "100": {"name": "A", "exes": ["a.exe"], "profile": "bad profile!"},
        "abc": {"name": "A", "exes": ["a.exe"]},
        "101": "str", "102": {"name": "", "exes": ["a.exe"]}, "103": {"name": "N", "exes": []},
        "104": {"name": "N", "exes": ["a/b/c/d/e/f/g/h/i.exe", "ok4.exe"], "profile": "p4"},
        "105": {"name": "N5", "exes": "ab", "profile": "p5"},
        "custom:": {"name": "C", "exes": ["c.exe"]}, "custom:x.exe": {"name": "C", "exes": ["X.EXE"], "profile": "p6"},
        "custom:y.exe": {"name": "Cy", "exes": ["y.exe"], "custom": False}}}}
    sc.append(("settings_cleanup", {"cache_text": cache, "settings": bad_settings,
                                    "ops": [{"op": "status"}, {"op": "set_auto", "on": True}]}))
    sc.append(("settings_typeerror", {"cache_text": cache, "settings": {"games": {"map": {
        "100": {"name": "A", "exes": 5, "profile": "p"}}}}, "ops": [{"op": "status"}]}))
    cap_map = {f"{1000 + i}": {"name": f"G{i:03d}", "exes": [f"g{i}.exe"], "profile": "p"} for i in range(205)}
    sc.append(("settings_cap", {"cache_text": cache, "settings": {"games": {"map": cap_map}},
                                "ops": [{"op": "add_custom", "exe": "extra.exe"}]}))
    out = []
    for name, spec in sc:
        try:
            out.append(run_service(name, spec))
        except Exception as e:
            out.append({"name": name, "spec": spec, "constructor_error": f"{type(e).__name__}: {e}"})
    return out


# ---------------------------------------------------------------- autostart + tray rules
def load_api_methods():
    src = open(os.path.join(ROOT, "app_web.py"), encoding="utf-8").read()
    tree = ast.parse(src)
    cls = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "Api")
    want = {"get_autostart", "set_autostart", "_autostart_target"}
    funcs = [n for n in cls.body if isinstance(n, ast.FunctionDef) and n.name in want]
    assert {f.name for f in funcs} == want
    consts = [n for n in cls.body if isinstance(n, ast.Assign) and any(
        isinstance(t, ast.Name) and t.id in ("_AUTOSTART_KEY", "_AUTOSTART_NAME") for t in n.targets)]
    mod = ast.Module(body=[ast.ClassDef(name="MiniApi", bases=[], keywords=[], decorator_list=[],
                                        body=consts + funcs, type_params=[])], type_ignores=[])
    ast.fix_missing_locations(mod)
    return mod


class FakeWinreg(types.ModuleType):
    HKEY_CURRENT_USER = "HKCU"
    KEY_SET_VALUE = 2
    REG_SZ = 1

    def __init__(self):
        super().__init__("winreg")
        self.key_exists = True
        self.values = {}
        self.open_error = None
        self.set_error = None

    def OpenKey(self, hkey, sub, reserved=0, access=0):
        if self.open_error:
            raise OSError(self.open_error)
        if not self.key_exists:
            raise FileNotFoundError(2, "The system cannot find the file specified", None, 2)
        reg = self

        class K:
            def __enter__(s):
                return s

            def __exit__(s, *a):
                return False
        return K()

    def QueryValueEx(self, k, name):
        if name not in self.values:
            raise FileNotFoundError(2, "The system cannot find the file specified", None, 2)
        return self.values[name], 1

    def SetValueEx(self, k, name, res, typ, value):
        if self.set_error:
            raise PermissionError(self.set_error)
        self.values[name] = value

    def DeleteValue(self, k, name):
        if name not in self.values:
            raise FileNotFoundError(2, "The system cannot find the file specified", None, 2)
        del self.values[name]


def autostart_cases():
    fake = FakeWinreg()
    sys.modules["winreg"] = fake
    tray_mod = tray
    ns = {"sys": types.SimpleNamespace(platform="win32", frozen=True, executable="C:\\Program Files\\Aether\\AetherHE.exe"),
          "os": os, "tray": tray_mod, "HERE": "C:\\src"}
    exec(compile(load_api_methods(), "app_web_methods", "exec"), ns)
    Api = ns["MiniApi"]
    api = Api()
    out = []

    def rec(op, r, arg=None):
        out.append({"op": op, "arg": arg, "r": r, "values": dict(fake.values), "key_exists": fake.key_exists})

    seq = [("get", None), ("set", True), ("get", None), ("set", True), ("set", 0), ("get", None), ("set", False),
           ("set", "yes"), ("get", None), ("delete_missing", None), ("key_missing", None), ("get", None),
           ("set", True), ("key_present", None), ("open_error", "denied"), ("get", None), ("set", True),
           ("open_error", None), ("set_error", "no write"), ("set", True), ("set_error", None),
           ("preset", "\"X:\\old\\app.exe\" --autostart"), ("get", None), ("set", None), ("get", None)]
    for op, arg in seq:
        if op == "get":
            rec("get", jv(api.get_autostart()))
        elif op == "set":
            rec("set", jv(api.set_autostart(arg)), arg)
        elif op == "delete_missing":
            fake.values.clear()
            rec("set_off_missing", jv(api.set_autostart(False)))
        elif op == "key_missing":
            fake.key_exists = False
            rec("key_missing", None)
        elif op == "key_present":
            fake.key_exists = True
            rec("key_present", None)
        elif op == "open_error":
            fake.open_error = arg
            rec("open_error", None, arg)
        elif op == "set_error":
            fake.set_error = arg
            rec("set_error", None, arg)
        elif op == "preset":
            fake.values["AetherHE"] = arg
            rec("preset", None, arg)
    # non-windows
    for plat in ("linux",):
        ns["sys"].platform = plat
        out.append({"op": f"get@{plat}", "arg": None, "r": jv(api.get_autostart()), "values": {}, "key_exists": True})
        out.append({"op": f"set@{plat}", "arg": True, "r": jv(api.set_autostart(True)), "values": {}, "key_exists": True})
    ns["sys"].platform = "win32"
    targets = []
    for exe_path in ["C:\\Program Files\\Aether\\AetherHE.exe", "D:\\a b\\x.exe", "/opt/aether/AetherHE"]:
        ns["sys"].executable = exe_path
        targets.append({"exe": exe_path, "target": api._autostart_target()})
    del sys.modules["winreg"]
    return {"ops": out, "targets": targets}


def tray_cases():
    d = tempfile.mkdtemp(prefix="aether-games-tray-")
    path = os.path.join(d, "settings.json")
    texts = [None, "{broken", "[]", "5", "null", "{}", '{"startMinimized": true}', '{"startMinimized": false}',
             '{"startMinimized": 1}', '{"startMinimized": 0}', '{"startMinimized": "yes"}',
             '{"startMinimized": ""}', '{"startMinimized": []}', '{"startMinimized": [0]}',
             '{"startMinimized": null}', '{"startMinimized": {"a": 1}}', '{"x": 1}', "\ufeff{\"startMinimized\": true}"]
    argvs = [[], ["--minimized"], ["--autostart"], ["--autostart", "--minimized"], ["x", "--autostart"],
             ["--Autostart"], ["--minimized=1"], None]
    out = []
    for text in texts:
        if text is None:
            if os.path.exists(path):
                os.remove(path)
        else:
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write(text)
        pref = tray.start_minimized_pref(path)
        out.append({"text": text, "pref": pref,
                    "hidden": [tray.start_hidden(a, path) for a in argvs],
                    "wants": [tray.wants_minimized(a) for a in argvs],
                    "login": [tray.launched_at_login(a) for a in argvs]})
    sets = [None, "{broken", "[1]", '{"a": 1, "b": {"c": [1, 2]}}', '{"b": 2, "a": 1}',
            '{"startMinimized": true, "name": "caf\u00e9 \u2603 \U0001F600"}', "{}"]
    set_out = []
    for text in sets:
        for on in (True, False):
            if text is None:
                if os.path.exists(path):
                    os.remove(path)
            else:
                with open(path, "w", encoding="utf-8", newline="") as f:
                    f.write(text)
            r = tray.set_start_minimized_pref(path, on)
            with open(path, "r", encoding="utf-8") as f:
                after = f.read()
            keys = list(json.loads(after).keys())
            set_out.append({"text": text, "on": on, "r": r, "after": after, "sorted": keys == sorted(keys)})
    shutil.rmtree(d, ignore_errors=True)
    return {"pref_cases": out, "argvs": argvs, "set_cases": set_out}


def main():
    out = {
        "source": "games.py + app_web.py autostart methods + tray.py start rules (python reference)",
        "norm": norm_cases(),
        "parse_detectable": detectable_cases(),
        "parse_cache": cache_cases(),
        "index": index_cases(),
        "scan": scan_cases(),
        "programs": programs_cases(),
        "switcher": switcher_scripts(),
        "services": service_scenarios(),
        "autostart": autostart_cases(),
        "tray": tray_cases(),
    }
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        json.dump(out, f, sort_keys=True, separators=(",", ":"))
        f.write("\n")
    n_sw = sum(len(s["ops"]) for s in out["switcher"])
    n_srv = sum(len(s.get("out", [])) for s in out["services"])
    print(f"wrote {len(out['norm'])} norm, {len(out['parse_detectable'])} detectable, "
          f"{len(out['parse_cache'])} cache, {len(out['index'])} index, {len(out['scan'])} scan, "
          f"{len(out['programs'])} programs, {len(out['switcher'])} switcher scripts ({n_sw} ops), "
          f"{len(out['services'])} service scenarios ({n_srv} ops), "
          f"{len(out['autostart']['ops'])} autostart ops, {len(out['tray']['pref_cases'])} tray pref cases, "
          f"{len(out['tray']['set_cases'])} tray set cases -> {os.path.relpath(OUT, ROOT)}")


if __name__ == "__main__":
    main()
