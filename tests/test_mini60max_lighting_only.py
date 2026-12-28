"""MINI60HE Max (0C45:80A1): the HFD protocol of the MINI 60 HE PRO, with
lighting the only capability captured from this board (issue #4). Every other
write must be refused before a byte reaches it."""
import pytest

import boards
import drivers
import protocol_mini60 as pm

REG = boards.load_registry()
MAX = REG.by_slug("aula-mini60he-max")


class Dev:
    """Records writes; replies to nothing."""

    def __init__(self):
        self.writes = []

    def is_open(self):
        return True

    def open(self):
        pass

    def write(self, data):
        self.writes.append(list(data))
        return len(data)

    def read(self, *a, **k):
        return []


def test_registry_entry():
    assert MAX.protocol == "protocol_mini60"
    assert MAX.keymap.endswith("aula-mini60he-pro.json")
    assert MAX.capabilities["lighting"] is True
    assert MAX.capabilities["actuation"] == MAX.capabilities["perKeyRgb"] == "wip"
    assert [k for k, v in MAX.capabilities.items() if v is True] == ["lighting"]
    assert MAX.offered is False
    assert MAX.lighting["hostEngine"] is False
    dongle = REG.by_slug("aula-mini60he-max-24g")
    assert dongle.protocol is None and dongle.keymap == MAX.keymap


def test_lighting_writes_the_captured_frame():
    dev = Dev()
    drv = drivers.get_driver(MAX, dev)
    assert drv.supports("lighting")
    drv.set_lighting(2, (0x90, 0xEE, 0x90), brightness=5, speed=4)
    assert dev.writes == [pm.to_report(pm.build_light(2, color_mode=0))]


REFUSED = [
    ("set_actuation", ([1], 0, 1.5)),
    ("set_per_key_rgb", ({1: (1, 2, 3)},)),
    ("begin_host_stream", ()),
    ("stream_frame", ({1: (1, 2, 3)},)),
    ("set_deadband", ({}, 0.1, 0.1)),
    ("set_switch", ({1: 1},)),
    ("set_poll_rate", (1,)),
    ("set_socd", ([],)),
    ("set_calibration", (True,)),
    ("set_gamepad_mode", (True,)),
    ("write_macro", (0, [])),
    ("bind_macro", (1, 0)),
    ("unbind_key", (1,)),
    ("set_key_remap", (1, 4)),
    ("set_advanced_socd", (1, 2, 4, 7, 3)),
    ("set_advanced_rs", (1, 2, 4, 7)),
    ("set_advanced_mt", (1, 40)),
    ("set_advanced_tgl", (1,)),
    ("set_advanced_dks", (1, 0, [1.0], [])),
    ("clear_advanced_key", (1,)),
    ("open_trigger_test", ([1],)),
]


@pytest.mark.parametrize("op,args", REFUSED, ids=[op for op, _ in REFUSED])
def test_everything_else_is_refused_without_a_byte(op, args):
    dev = Dev()
    drv = drivers.get_driver(MAX, dev)
    with pytest.raises(drivers.UnsupportedFeature):
        getattr(drv, op)(*args)
    assert dev.writes == []


def test_feature_probe_matches():
    drv = drivers.get_driver(MAX, Dev())
    for f in ("actuation", "per_key_rgb", "host_effects", "deadband", "macros",
              "key_remap", "advanced_keys", "socd", "travel_stream"):
        assert not drv.supports(f), f


def test_the_pro_is_not_restricted():
    drv = drivers.get_driver(REG.by_slug("aula-mini60he-pro"), Dev())
    assert drv.supports("actuation") and drv.supports("per_key_rgb")


def test_sayo_lighting_is_wip():
    assert REG.by_slug("aula-win60he-pro").capabilities["lighting"] == "wip"
