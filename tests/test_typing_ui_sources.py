"""The Writing section (internal id "typing"; source checks). Writing mode is a
system-wide hook; the page is one switch and a few settings: no text entry, and
only a user action (a click, the end of a slider drag or key press) may change
anything (leaving the page must never touch writing mode).

No `import app_web` here: it needs the hid DLL, and nothing below does."""
import os
import re
import shutil
import subprocess

import pytest

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(HERE, "ui", "runtime_src")
NODE = shutil.which("node")


def _read(*parts):
    with open(os.path.join(SRC, *parts), encoding="utf-8") as fh:
        return fh.read()


def _code(text):
    """Source without block and whole-line // comments (they may name things)."""
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    return re.sub(r"(?m)^\s*//.*$", "", text)


PAGE = _code(_read("workspaces", "typing.jsx"))
SETTINGS = _read("workspaces", "settings.jsx")


def test_page_registers_and_is_wired():
    assert "window.AetherWorkspaces.TYPING_PAGE = TypingPage;" in PAGE
    desk = _read("src", "desktop.jsx")
    ids = re.findall(r'\{ id: "(\w+)",\s+label:', desk[desk.index("const SECTION_DEFS"):])
    assert ids[ids.index("gamepad"):ids.index("settings") + 1] == ["gamepad", "typing", "settings"]
    assert re.search(r'id: "typing",\s+label: "Writing"', desk)
    app = _read("src", "app.jsx")
    assert "window.AetherWorkspaces.TYPING_PAGE;" in app
    assert 'section === "typing" && TypingPage' in app
    assert 'data-section="typing"' in app and "<TypingPage {...ctx}/>" in app
    assert 'typing: comingSoon("Writing"),' in app


def test_settings_has_no_typing_card():
    for gone in ('id: "typing"', "TypingWidget", "TYPING_MODES", "typingFnLine", "typing_set", "typing_status"):
        assert gone not in SETTINGS, gone


def test_page_has_no_text_entry():
    # A range slider is the one input there is; nothing to type into.
    assert "<textarea" not in PAGE and "contentEditable" not in PAGE
    inputs = re.findall(r"<input\b[^>]*", PAGE)
    assert inputs and all('type="range"' in i for i in inputs), inputs
    assert not re.search(r'type="(text|search|password|email|url|tel|number)"', PAGE)


def test_the_page_is_short_and_plain():
    # "Too many words", then "not very intuitive": the page shows an example, and the settings wait behind Options.
    assert "const HOW" not in PAGE and "How it works" not in PAGE
    assert 'useState(false);      // "Options", closed by default' in PAGE
    page = PAGE[PAGE.index("function TypingPage"):]
    assert page.index('label="Writing mode"') < page.index("<Demo ") < page.index("{open && (") < page.index("<Row ")
    # The two facts nobody should have to open anything to learn.
    assert "Turn it off before typing a password. Nothing you type is saved." in page[:page.index("{open && (")]
    # Real semantics.
    for needle in ('role="switch"', 'role="radiogroup"', 'role="radio"', 'type="range"', "aria-expanded",
                   "focus-visible", "prefers-reduced-motion"):
        assert needle in PAGE, needle
    # Nothing about the old modes or the lights the old page offered.
    for gone in ("Ghost text", "Tab only", "Typing assist", "flash:", 'mode: "off"'):
        assert gone not in PAGE, gone


def test_only_a_user_action_changes_anything():
    # The bridge's setter appears only inside the one helper...
    start = PAGE.index("const set = async (patch) => {")
    end = PAGE.index("\n  };\n", start)
    uses = [m.start() for m in re.finditer("typing_set", PAGE)]
    assert uses and all(start < i < end for i in uses)
    # ...and the helper is only ever called from an event handler (a click, or the end of a slider gesture).
    calls = [m.start() for m in re.finditer(r"(?<![\w.])set\(", PAGE)]
    assert calls
    handlers = ("onClick={() =>", "onChange={(e) =>", "const commitSlider", "const pickChoice")
    for i in calls:
        before = PAGE[:i]
        assert any(before.rfind(h) > before.rfind("\n\n") - 400 and before.rfind(h) != -1 for h in handlers), \
            PAGE[i - 80:i + 40]
    # The example only draws: it knows neither the bridge nor the setter.
    demo = PAGE[PAGE.index("function Demo("):PAGE.index("function TypingPage")]
    assert "pywebview" not in demo and not re.search(r"(?<![\w.])set\(", demo) and "clearTimeout(id)" in demo
    assert "prefers-reduced-motion" in demo
    # The page's one effect: it polls, and its cleanup only stops the poll.
    page = PAGE.index("function TypingPage")
    assert PAGE.count("useEffect(", page) == 1
    effect = PAGE[PAGE.index("useEffect(() => {", page):start]
    assert "set(" not in re.sub(r"set(St|NoBridge|Interval)\(", "", effect)
    assert "setInterval(refresh, POLL_MS)" in effect and "clearInterval(id)" in effect
    assert "const POLL_MS = 2000;" in PAGE


def test_the_slider_writes_once_at_the_end_of_the_gesture_never_while_dragging():
    change = PAGE[PAGE.index("onChange={(e) => {"):PAGE.index("onPointerUp={commitSlider}")]
    # While a pointer or key is down, onChange only moves the local value.
    assert "if (!held.current" in change
    assert "onPointerUp={commitSlider}" in PAGE and "onKeyUp={commitSlider}" in PAGE
    commit = PAGE[PAGE.index("const commitSlider"):PAGE.index("const pickChoice")]
    assert "set({ actuationMm: draft })" in commit


def test_every_contract_setting_is_offered():
    for patch in ("set({ enabled:", "set({ mode:", "set({ lights: { suggestions:", "set({ guard:",
                  "set({ fnKeys:", "set({ actuationMm:"):
        assert patch in PAGE, patch
    for key in ("supported", "enabled", "mode", "toggleKey", "gamePaused", "fnKeys",
                "lights", "error", "options", "actuationMm", "actuationRange"):
        assert re.search(r"\b%s\b" % key, PAGE), key
    # The switch reacts at once and goes back with the reason if turning on failed.
    assert "setWantOn(" in PAGE and "working=" in PAGE


def test_what_the_board_cannot_do_is_shown_not_offered():
    # Off the WIN 60 HE writing mode cannot set key feel or the Fn shortcut, and some boards get no lights:
    # the page reads `available` and says so instead of showing live controls.
    assert "st.available" in PAGE
    for part in ("avail.actuation === false", "avail.fnKeys === false", "avail.lights === false"):
        assert part in PAGE, part
    assert PAGE.count('"Not available on this keyboard"') >= 1
    page = PAGE[PAGE.index("function TypingPage"):]
    feel = page[page.index('<Row id="feel"'):page.index('<Row id="hints"')]
    assert "noFeel" in feel and "disabled={!usable || mm === null || noFeel}" in feel
    hints = page[page.index('<Row id="hints"'):page.index('<Row id="secrets"')]
    assert "noLights" in hints
    shortcut = page[page.index('<Row id="shortcut"'):]
    assert "noShortcut" in shortcut
    # The summary sits outside Options, so nobody has to open anything to learn it.
    assert page.index("{missing.length > 0") < page.index("{open && (")


def test_settings_default_cards_do_not_overlap():
    table = SETTINGS[SETTINGS.index("const SETTINGS_WIDGETS"):]
    rects = {m[0]: tuple(map(int, m[1:])) for m in re.findall(
        r'id: "(\w+)",.*?default: \{ x: (\d+),\s*y: (\d+),\s*w: (\d+),\s*h: (\d+) \}', table)}
    assert len(rects) == table.count("render:") >= 8
    names = sorted(rects)
    for i, a in enumerate(names):
        for b in names[i + 1:]:
            ax, ay, aw, ah = rects[a]
            bx, by, bw, bh = rects[b]
            apart = ax + aw <= bx or bx + bw <= ax or ay + ah <= by or by + bh <= ay
            assert apart, f"{a} overlaps {b}"


@pytest.mark.skipif(NODE is None, reason="node not installed")
def test_built_page_parses_and_is_in_the_runtime():
    subprocess.run([NODE, "--check", os.path.join(SRC, "build", "ws_typing.js")], check=True)
    with open(os.path.join(HERE, "ui", "index_runtime.html"), encoding="utf-8") as fh:
        html = fh.read()
    assert 'data-mod="ws_typing"' in html and "TYPING_PAGE" in html
    # The built copy is the current build, and it comes before app.js reads it.
    assert _read("build", "ws_typing.js") in html
    assert html.index('data-mod="ws_typing"') < html.index('data-mod="app"')
