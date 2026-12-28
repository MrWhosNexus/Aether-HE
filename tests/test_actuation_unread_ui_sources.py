"""A key the keyboard has not reported is drawn as unknown, never with the
slider's value: with a silent read-back, moving the slider used to change the
number on every key and look like all of them had been rewritten."""
import os
import re

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(HERE, "ui", "runtime_src")


def _read(*parts):
    with open(os.path.join(SRC, *parts), encoding="utf-8") as fh:
        return fh.read()


def test_key_draws_a_dash_when_its_actuation_point_is_unknown():
    kb = _read("src", "keyboard.jsx")
    assert 'actuationPoint == null ? "—" : actuationPoint.toFixed(2)' in kb
    assert '{actuationPoint != null && (\n            <span aria-hidden data-act-bar' in kb


def test_board_views_never_fall_back_to_the_slider_value():
    for name in ("actuation.jsx", "dashboard.jsx"):
        src = _read("workspaces", name)
        assert re.search(r"actuationPoint(: |=\{)null\b", src), name
        assert not re.search(r"actuationPoint(: |=\{)(typeof ctx\.)?actuation\b", src), name


def test_apply_tells_no_answer_apart_from_a_different_value():
    app = _read("src", "app.jsx")
    assert "The keyboard did not answer" in app
    assert "Read-back differs from what was written on ${off.length} key(s)" in app
    assert "missing.length + off.length" not in app


def test_unknown_keys_drop_their_old_values():
    app = _read("src", "app.jsx")
    assert "forgetPerKey(missing)" in app
    assert "forgetPerKey(codes)" in app
    assert "r.no_reply" in app


def test_built_bundle_has_the_unread_dash():
    built = _read("build", "keyboard.js")
    assert "data-act-bar" in built


def test_success_is_only_claimed_for_a_confirmed_write():
    app = _read("src", "app.jsx")
    assert "confirmed: !missing.length && !off.length" in app
    assert "confirmed: false" in app
    assert "if (r && r.ok && r.confirmed) flash(" in _read("workspaces", "actuation.jsx")
    an = _read("workspaces", "analytics.jsx")
    assert an.count("r && r.ok && r.confirmed") == 2
    assert an.count("sent, but not confirmed by the keyboard") == 2
