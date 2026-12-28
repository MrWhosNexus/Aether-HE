# PyInstaller spec for Aether Capture, the standalone diagnostic tool (Windows).
# Build:  venv-web\Scripts\pyinstaller --clean --noconfirm AetherCapture.spec
# Output: dist\AetherCapture.exe  (one file)
block_cipher = None

# boards.py and device_state.py read these relative to their own __file__,
# which is under sys._MEIPASS when frozen.
datas = [
    ("data/board_registry.json", "data"),
    ("ui/keymap.json", "ui"),
    ("ui/layouts/*.json", "ui/layouts"),
]

hidden = [
    "hid",
    # device_state.py imports this via a runtime sys.path.insert(".../tools").
    "validate_keymap",
    # Imported inside a function by aether_capture.py.
    "capture_tool.gui",
    # Resolved by NAME from data/board_registry.json's `protocol` field. Pinned
    # by tests/test_capture_packaging.py.
    "protocol",
    "protocol_mini60",
    "protocol_magnet",
    "protocol_sonix",
    "protocol_sayo",
]

a = Analysis(
    ["aether_capture.py"],
    pathex=[".", "tools"],
    binaries=[],
    datas=datas,
    hiddenimports=hidden,
    hookspath=[],
    runtime_hooks=[],
    # The app's dependencies; nothing in the capture import graph loads them.
    # tkinter stays: it is the tool's window.
    excludes=[
        "webview", "pythonnet", "clr_loader", "customtkinter", "numpy",
        "soundcard", "PIL", "pystray", "vgamepad", "evdev", "usb",
    ],
    cipher=block_cipher,
    noarchive=False,
)
pyz = PYZ(a.pure, a.zipped_data, cipher=block_cipher)

exe = EXE(
    pyz,
    a.scripts,
    a.binaries,
    a.zipfiles,
    a.datas,
    [],
    name="AetherCapture",
    debug=False,
    bootloader_ignore_signals=False,
    strip=False,
    upx=False,
    console=False,
    icon="ui/assets/logo.ico",
)
