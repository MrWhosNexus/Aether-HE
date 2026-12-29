function _extends() { return _extends = Object.assign ? Object.assign.bind() : function (n) { for (var e = 1; e < arguments.length; e++) { var t = arguments[e]; for (var r in t) ({}).hasOwnProperty.call(t, r) && (n[r] = t[r]); } return n; }, _extends.apply(null, arguments); }
(() => {
  const {
    useState,
    useEffect,
    useRef,
    useMemo
  } = React;
  const {
    IFolder,
    IKeyboard,
    IBulb,
    IGauge,
    ICrosshair,
    IGrid,
    IPlug,
    IPower,
    IChevron,
    IChevronD,
    ICheck,
    IEdit,
    IRefresh,
    IZap,
    ISave,
    ILink,
    IUnlink,
    IPalette,
    IActivity,
    IWaves,
    ISettings,
    ITrash,
    IPlus,
    ICpu,
    ILayers,
    IMore,
    IDownload
  } = window.AetherIcons;
  const {
    KeyboardPanel
  } = window.AetherKeyboard;
  const {
    KeymapSection,
    ActuationSection,
    LightingSection,
    SOCDSection,
    GamepadSection,
    OtherSection,
    ActuationToolbar
  } = window.AetherSections;
  const {
    ThemePopup,
    useTheme
  } = window.AetherTheme;

  // Desktop-widget shell (foundation) + section widget registries.
  const {
    Workspace,
    TopBar: DesktopTopBar,
    SECTION_DEFS
  } = window.AetherDesktop;
  const SetupWizard = window.AetherWizard && window.AetherWizard.SetupWizard;
  const BoardSubmit = window.AetherBoardSubmit && window.AetherBoardSubmit.BoardSubmit;

  // Board awareness (PER_BOARD_PARITY_PLAN.md step 4) — all guarded so a missing
  // component file degrades to exactly the previous single-board UI.
  const AetherBoard = window.AetherBoard || {};
  const BoardContext = AetherBoard.BoardContext;
  const makeBoardContextValue = AetherBoard.makeBoardContextValue;
  const BoardPicker = window.AetherBoardPicker && window.AetherBoardPicker.BoardPicker;
  const UnsupportedNotices = window.AetherNotices && window.AetherNotices.UnsupportedNotices;

  // Placeholder for sections not yet built by later waves — a single
  // "coming soon" widget so the workspace surface isn't blank.
  const comingSoon = label => [{
    id: "soon",
    title: label,
    default: {
      x: 60,
      y: 48,
      w: 420,
      h: 220
    },
    min: {
      w: 300,
      h: 160
    },
    render: () => /*#__PURE__*/React.createElement("div", {
      className: "grid place-items-center h-full text-center px-6"
    }, /*#__PURE__*/React.createElement("div", null, /*#__PURE__*/React.createElement("div", {
      className: "font-title text-[22px] text-[var(--text)] mb-1"
    }, label), /*#__PURE__*/React.createElement("div", {
      className: "font-mono text-[11px] uppercase tracking-[0.22em] text-[var(--text-faint)]"
    }, "workspace coming soon")))
  }];

  // Registry: section id → widget array, sourced from each workspace file's
  // window.AetherWorkspaces.<SECTION>_WIDGETS export; falls back to a placeholder
  // if a workspace file failed to load.
  const wsArr = (key, label) => {
    const a = window.AetherWorkspaces && window.AetherWorkspaces[key] || [];
    return a.length ? a : comingSoon(label);
  };
  // The Dashboard (roadmap Phase 5) is ONE composed page, not a widget
  // desktop: workspaces/dashboard.jsx exports a component as DASHBOARD_PAGE.
  // If that file failed to load, the "coming soon" placeholder shows instead.
  const DashboardPage = window.AetherWorkspaces && window.AetherWorkspaces.DASHBOARD_PAGE;
  // Writing (internal id "typing") is a composed page too (one switch, a few settings): workspaces/typing.jsx.
  const TypingPage = window.AetherWorkspaces && window.AetherWorkspaces.TYPING_PAGE;
  const WIDGETS = {
    dashboard: comingSoon("Dashboard"),
    typing: comingSoon("Writing"),
    actuation: wsArr("ACTUATION_WIDGETS", "Actuation"),
    keymap: wsArr("KEYMAP_WIDGETS", "Keymap"),
    macros: wsArr("MACROS_WIDGETS", "Macros"),
    analytics: wsArr("ANALYTICS_WIDGETS", "Analytics"),
    lighting: wsArr("LIGHTING_WIDGETS", "Lighting"),
    socd: wsArr("SOCD_WIDGETS", "SOCD"),
    gamepad: wsArr("GAMEPAD_WIDGETS", "Gamepad"),
    settings: wsArr("SETTINGS_WIDGETS", "Settings")
  };

  // Sections that exist only when the active board declares the capability
  // (registry flag === true). With NO board data at all (bridge down, plain
  // browser) the gate fails open like every other capability gate; a "wip"
  // (source-only) or false flag hides the tab, so other boards never see a
  // Macros section they cannot drive. Analytics needs the host-side key
  // statistics (keyStats: a board with a live travel stream).
  const SECTION_CAPS = {
    macros: "macros",
    analytics: "keyStats"
  };
  const sectionAllowed = (id, board) => {
    // A tab that no longer exists (a remembered "writing" from the in-app Writing tab) falls back to the Dashboard.
    if (!SECTION_DEFS.some(sdef => sdef.id === id)) return false;
    const cap = SECTION_CAPS[id];
    if (!cap) return true;
    const caps = board && board.capabilities;
    if (!caps || typeof caps !== "object") return true; // fail-open on unknown
    return caps[cap] === true;
  };

  /* ============================================================
     HID bridge — talks to the native Python Api (window.pywebview.api).
     Every control calls these with real, structured values; there is NO
     DOM/CSS scraping. Safely no-ops when run outside the webview.
     ============================================================ */
  const getApi = () => window.pywebview && window.pywebview.api || null;

  // Honest-failure tap: when the backend refuses an operation with
  // {ok:false, unsupported:true, feature, error} (per-board capability gating),
  // broadcast it so the App can surface the reason instead of the call failing
  // silently. Results pass through UNCHANGED, so every existing caller behaves
  // exactly as before — and on a fully-supported board (Aula Win60 HE) the
  // backend never returns `unsupported`, so this never fires there.
  const unsupportedListeners = new Set();
  const emitUnsupported = (name, res) => {
    unsupportedListeners.forEach(fn => {
      try {
        fn(name, res);
      } catch {}
    });
  };
  const tapUnsupported = name => r => {
    if (r && r.ok === false && r.unsupported) emitUnsupported(name, r);
    return r;
  };
  const apiCall = (name, ...args) => {
    const api = getApi();
    if (!api || typeof api[name] !== "function") return Promise.resolve({
      ok: false,
      error: "no bridge"
    });
    try {
      return Promise.resolve(api[name](...args)).then(tapUnsupported(name));
    } catch (e) {
      return Promise.resolve({
        ok: false,
        error: String(e)
      });
    }
  };
  // Run bridge calls ONE AFTER ANOTHER. pywebview executes every js_api call on
  // a fresh Python thread, so `apiCall(a); apiCall(b);` gives no ordering
  // guarantee between a and b — use this wherever order matters (e.g. stop the
  // host effect engine, THEN write a firmware mode). Resolves to the last result.
  const callSeq = calls => calls.reduce((p, c) => p.then(() => apiCall(...c)), Promise.resolve());
  // A write whose outcome is shown to the user: always resolves to a reply,
  // whether the bridge answered, returned nothing or threw.
  const bridgeReply = (name, ...args) => apiCall(name, ...args).then(r => r || {
    ok: false,
    error: "no reply"
  }, e => ({
    ok: false,
    error: String(e && e.message || e)
  }));
  const hexToRgbArr = hex => {
    const m = /^#?([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(hex || "");
    return m ? [parseInt(m[1], 16), parseInt(m[2], 16), parseInt(m[3], 16)] : [0, 0, 0];
  };
  // Non-array input (a malformed bridge reply) renders black instead of throwing:
  // an exception here unmounted the whole app.
  const rgbToHex = rgb => "#" + (Array.isArray(rgb) ? rgb : [0, 0, 0]).map(c => Math.max(0, Math.min(255, c | 0)).toString(16).padStart(2, "0")).join("");
  // Lighting %→firmware steps. `max` comes from the active board's registry
  // (lighting.brightnessMax/speedMax); the default 4 is the Win60 scale and
  // makes these exactly the legacy functions (0% = off). Boards with a
  // different scale (MINI 60 HE PRO: 0..5) pass their own max.
  const briByte = (pct, max = 4) => pct <= 0 ? 0 : Math.max(1, Math.min(max, Math.ceil(pct / 100 * max)));
  const spdByte = (pct, max = 4) => Math.max(1, Math.min(max, Math.round(pct / 100 * (max - 1)) + 1));
  // Firmware light modes (decoded from the official driver: cmd 7, byte5=mode,
  // refreshColorView() defines each mode's controls). Each entry: the firmware
  // mode byte, whether it uses a background color (2-color), a speed control, what
  // kind of direction control it exposes, and whether Full-RGB applies.
  // dir: "none" | "lr" (left/right) | "ud" (up/down) | "all" (4-way+gather/spread)
  //      | "rotate" (CW/CCW) | "gather" (gather/spread).  custom (10) = per-key.
  const FW_MODES = {
    static: {
      byte: 0,
      bg: false,
      speed: false,
      dir: "none",
      full: false
    },
    breath: {
      byte: 1,
      bg: true,
      speed: true,
      dir: "none",
      full: true
    },
    wave: {
      byte: 2,
      bg: true,
      speed: true,
      dir: "all",
      full: true
    },
    neon: {
      byte: 3,
      bg: true,
      speed: true,
      dir: "none",
      full: true
    },
    radar: {
      byte: 4,
      bg: true,
      speed: true,
      dir: "rotate",
      full: true
    },
    reactive: {
      byte: 6,
      bg: true,
      speed: true,
      dir: "none",
      full: true
    },
    // VENDOR-CORRECTED (hed.aulacn.com config__language.json, lightMode<N>, and
    // the board's own readLightList): byte 7 = Aurora (gather/spread), byte 11 =
    // Cross (no direction), byte 16 = Fireworks. The old table had those three
    // swapped, so e.g. picking "Fireworks" made the firmware render Cross.
    aurora: {
      byte: 7,
      bg: true,
      speed: true,
      dir: "gather",
      full: true
    },
    ripple: {
      byte: 8,
      bg: true,
      speed: true,
      dir: "none",
      full: true
    },
    twinkle: {
      byte: 9,
      bg: true,
      speed: true,
      dir: "none",
      full: true
    },
    custom: {
      byte: 10,
      bg: false,
      speed: false,
      dir: "none",
      full: false
    },
    cross: {
      byte: 11,
      bg: true,
      speed: true,
      dir: "none",
      full: true
    },
    frenzy: {
      byte: 16,
      bg: true,
      speed: true,
      dir: "none",
      full: true
    },
    speedres: {
      byte: 12,
      bg: true,
      speed: false,
      dir: "ud",
      full: true
    },
    autorip: {
      byte: 14,
      bg: true,
      speed: true,
      dir: "none",
      full: true
    },
    striation: {
      byte: 15,
      bg: true,
      speed: true,
      dir: "lr",
      full: true
    },
    fireworks: {
      byte: 16,
      bg: true,
      speed: true,
      dir: "none",
      full: true
    }
  };
  const MODE_BYTE = Object.fromEntries(Object.entries(FW_MODES).map(([k, v]) => [k, v.byte]));
  // SOCD key labels (BASIC/EXTENDED) → design data-code, from the keyboard layout.
  const LABEL_TO_CODE = (() => {
    const map = {};
    // ALL_ROWS: every board layout's keys, so 68-key labels (Del, ↑ ...) resolve too.
    const KBm = window.AetherKeyboard || {};
    (KBm.ALL_ROWS || KBm.KB_ROWS || []).flat().forEach(([label, _u, code]) => {
      if (label && code && !(label in map)) map[label] = code;
    });
    return map;
  })();

  // SOCD tab rows ({k1, k2, mode} with key LABELS) -> set_socd pairs (design
  // codes). Rows missing a key are skipped; [] clears the board's pairs. A later
  // row over the SAME two keys (either order) is dropped: the firmware only
  // honours the first pair for a key pair (A=D M2 + D=A M2 acted as A=D M2).
  // `mode` is the vendor's model NUMBER (1..4) and is what the bridge takes:
  // each board's driver turns it into its own wire byte (the Win60 subtracts
  // one, the others send it as is). See components/socd-model.jsx.
  const {
    SOCD_REV,
    modelOf: socdModelOf,
    migrateState: migrateSocdState
  } = window.AetherSocd;
  const socdPairsFrom = rows => {
    const seen = new Set();
    return (rows || []).filter(p => p && p.k1 && p.k2).map(p => ({
      model: socdModelOf(p.mode),
      key1: LABEL_TO_CODE[p.k1] || p.k1,
      key2: LABEL_TO_CODE[p.k2] || p.k2
    })).filter(p => {
      const k = [p.key1, p.key2].sort().join("+");
      if (seen.has(k)) return false;
      seen.add(k);
      return true;
    });
  };

  // A saved profile's board-side settings for Api.apply_profile_to_board (game
  // auto-switch). A field the profile never stored is null, so the board keeps
  // what it has instead of receiving a default.
  const profileBoardSpec = st => {
    const s = st || {};
    const num = v => typeof v === "number" && isFinite(v) ? v : null;
    return {
      actuation: num(s.actuation),
      rtEnabled: !!s.rtEnabled,
      rtPress: num(s.rtPress) ?? 0.05,
      rtRelease: num(s.rtRelease) ?? 0.05,
      socd: Array.isArray(s.socdProfiles) ? socdPairsFrom(migrateSocdState(s).socdProfiles) : null
    };
  };

  // Keymap target label → USB HID usage code (page 0x07). Used by Remap Key.
  const HID_BY_LABEL = (() => {
    const m = {};
    "ABCDEFGHIJKLMNOPQRSTUVWXYZ".split("").forEach((c, i) => {
      m[c] = 0x04 + i;
    });
    // number row (label forms used by BASIC_KEYS): 1..9 then 0
    [["1!", 0x1e], ["2@", 0x1f], ["3#", 0x20], ["$4", 0x21], ["5%", 0x22], ["6^", 0x23], ["7&", 0x24], ["8*", 0x25], ["9(", 0x26], ["0)", 0x27]].forEach(([k, v]) => {
      m[k] = v;
    });
    Object.assign(m, {
      "Enter": 0x28,
      "Esc": 0x29,
      "Back": 0x2a,
      "Tab": 0x2b,
      "Space": 0x2c,
      "-_": 0x2d,
      "=+": 0x2e,
      "{[": 0x2f,
      "}]": 0x30,
      "\\|": 0x31,
      ";:": 0x33,
      "'\"": 0x34,
      "`~": 0x35,
      ",<": 0x36,
      ".>": 0x37,
      "/?": 0x38,
      "Caps": 0x39,
      "F1": 0x3a,
      "F2": 0x3b,
      "F3": 0x3c,
      "F4": 0x3d,
      "F5": 0x3e,
      "F6": 0x3f,
      "F7": 0x40,
      "F8": 0x41,
      "F9": 0x42,
      "F10": 0x43,
      "F11": 0x44,
      "F12": 0x45,
      "PrtSc": 0x46,
      "ScrLk": 0x47,
      "Pause": 0x48,
      "Ins": 0x49,
      "Home": 0x4a,
      "PgUp": 0x4b,
      "Del": 0x4c,
      "End": 0x4d,
      "PgDn": 0x4e,
      "Right": 0x4f,
      "Left": 0x50,
      "Down": 0x51,
      "Up": 0x52,
      "Menu": 0x65,
      "<>": 0x64,
      "L-Ctrl": 0xe0,
      "L-Shift": 0xe1,
      "L-Alt": 0xe2,
      "L-Win": 0xe3,
      "R-Ctrl": 0xe4,
      "R-Shift": 0xe5,
      "R-Alt": 0xe6,
      "R-Win": 0xe7
    });
    return m;
  })();

  // Profiles are dynamic (add/rename/duplicate/delete) and live in settings.json.
  // SEED_PROFILE is the very first profile created on a fresh install; everything
  // else is created at runtime by the user.
  const SEED_PROFILE = {
    id: "p1",
    name: "Default",
    state: {}
  };

  // Migrate the old per-key blob shape ({"profile-p1": {...}, "profile-p2": {...}})
  // to the new {profiles:[...], activeProfile, globals} shape so nobody loses
  // their existing settings file.
  // Every profile's SOCD rows are renumbered once on the way in (see
  // components/socd-model.jsx): a state without the `socdRev` stamp holds the
  // byte older builds sent, not the model number.
  const withSocdMigrated = settings => settings && Array.isArray(settings.profiles) ? {
    ...settings,
    profiles: settings.profiles.map(p => p && p.state ? {
      ...p,
      state: migrateSocdState(p.state)
    } : p)
  } : settings;
  const migrateSettings = raw => withSocdMigrated(migrateSettingsShape(raw));
  const migrateSettingsShape = raw => {
    if (!raw || typeof raw !== "object") return null;
    if (Array.isArray(raw.profiles)) return raw; // already new shape
    const profs = [];
    for (const k of Object.keys(raw)) {
      if (!k.startsWith("profile-")) continue;
      const id = k.slice("profile-".length);
      const nm = id === "default" ? "Default" : id.toUpperCase();
      profs.push({
        id,
        name: nm,
        state: raw[k] || {}
      });
    }
    if (!profs.length) return null;
    return {
      profiles: profs,
      activeProfile: profs[0].id,
      globals: {}
    };
  };

  // Platform passed in the launch URL fragment by app_web.main() (#v=..&pf=darwin).
  // Read at module scope: this must be known BEFORE the first render, which an
  // async bridge call cannot guarantee. null when absent (e.g. opened in a plain
  // browser): the async platform_info result then decides.
  const PLATFORM_HINT = (() => {
    try {
      const m = /[#&]pf=([^&]+)/.exec(window.location.hash || "");
      return m ? decodeURIComponent(m[1]) : null;
    } catch {
      return null;
    }
  })();
  // macOS can never host a virtual gamepad (Apple entitlement, see gamepad.py).
  const PLATFORM_HINT_PAD = PLATFORM_HINT === "darwin" ? false : null;
  const NAV = [{
    id: "keymap",
    label: "Keymap",
    icon: /*#__PURE__*/React.createElement(IKeyboard, {
      size: 14
    })
  }, {
    id: "lighting",
    label: "Lighting",
    icon: /*#__PURE__*/React.createElement(IBulb, {
      size: 14
    })
  }, {
    id: "actuation",
    label: "Actuation",
    icon: /*#__PURE__*/React.createElement(IGauge, {
      size: 14
    })
  }, {
    id: "socd",
    label: "SOCD",
    icon: /*#__PURE__*/React.createElement(ICrosshair, {
      size: 14
    })
  }, {
    id: "gamepad",
    label: "Gamepad",
    icon: /*#__PURE__*/React.createElement(IZap, {
      size: 14
    })
  }, {
    id: "other",
    label: "Settings",
    icon: /*#__PURE__*/React.createElement(ISettings, {
      size: 14
    })
  }];

  /* ============================================================
     Profile dropdown — list, switch, rename, duplicate, delete, add new
     ============================================================ */
  const ProfileDropdown = ({
    profiles,
    activeId,
    onChange,
    onRename,
    onAdd,
    onDuplicate,
    onDelete
  }) => {
    const [open, setOpen] = useState(false);
    const [editing, setEditing] = useState(null);
    const [draft, setDraft] = useState("");
    const ref = useRef(null);
    useEffect(() => {
      const h = e => {
        if (ref.current && !ref.current.contains(e.target)) {
          setOpen(false);
          setEditing(null);
        }
      };
      document.addEventListener("mousedown", h);
      return () => document.removeEventListener("mousedown", h);
    }, []);
    const current = profiles.find(p => p.id === activeId) || profiles[0];
    if (!current) return null;
    const startEdit = p => {
      setEditing(p.id);
      setDraft(p.name);
    };
    const commit = () => {
      if (editing && onRename && draft.trim()) onRename(editing, draft.trim());
      setEditing(null);
    };
    const handleAdd = () => {
      const name = (window.prompt("New profile name", `Profile ${profiles.length + 1}`) || "").trim();
      if (!name) return;
      const dup = window.confirm("Start from a copy of the current profile? (Cancel = start blank.)");
      onAdd(name, dup);
      setOpen(false);
    };
    const handleDelete = p => {
      if (profiles.length <= 1) {
        window.alert("You need at least one profile.");
        return;
      }
      if (!window.confirm(`Delete "${p.name}"? This can't be undone.`)) return;
      onDelete(p.id);
    };
    return /*#__PURE__*/React.createElement("div", {
      className: "relative",
      ref: ref
    }, /*#__PURE__*/React.createElement("button", {
      onClick: () => setOpen(o => !o),
      className: "flex items-center gap-2.5 pl-2 pr-3 h-9 rounded-xl hover:bg-white/[0.04] transition-colors"
    }, /*#__PURE__*/React.createElement("span", {
      className: "grid place-items-center w-6 h-6 rounded-md bg-white/[0.04] text-[var(--text-dim)]"
    }, /*#__PURE__*/React.createElement(IFolder, {
      size: 12
    })), /*#__PURE__*/React.createElement("span", {
      className: "font-display text-[14px] font-medium text-[var(--text)]"
    }, current.name), /*#__PURE__*/React.createElement(IChevronD, {
      size: 13,
      className: `text-[var(--text-faint)] transition-transform ${open ? "rotate-180" : ""}`
    })), open && /*#__PURE__*/React.createElement("div", {
      className: "absolute top-full left-0 mt-1.5 w-[280px] p-1.5 menu-pop z-50 animate-[fadeIn_140ms_ease-out]"
    }, profiles.map(p => {
      const active = p.id === activeId;
      if (editing === p.id) {
        return /*#__PURE__*/React.createElement("div", {
          key: p.id,
          className: "px-1.5 h-9 flex items-center"
        }, /*#__PURE__*/React.createElement("input", {
          autoFocus: true,
          value: draft,
          onChange: e => setDraft(e.target.value),
          onKeyDown: e => {
            if (e.key === "Enter") commit();
            if (e.key === "Escape") setEditing(null);
          },
          onBlur: commit,
          className: "input w-full h-7 px-2 text-[var(--text)] font-display text-[13px] outline-none"
        }));
      }
      return /*#__PURE__*/React.createElement("div", {
        key: p.id,
        className: `w-full flex items-center gap-1 pl-2.5 pr-1 h-9 rounded-lg transition-colors
                            ${active ? "bg-[var(--accent)]/15 text-[var(--text)]" : "text-[var(--text-dim)] hover:bg-white/[0.04] hover:text-[var(--text)]"}`
      }, /*#__PURE__*/React.createElement("button", {
        onClick: () => {
          onChange(p.id);
          setOpen(false);
        },
        className: "flex-1 flex items-center gap-2 text-left min-w-0"
      }, /*#__PURE__*/React.createElement("span", {
        className: "font-display text-[13px] truncate"
      }, p.name), active && /*#__PURE__*/React.createElement(ICheck, {
        size: 12,
        className: "text-[var(--accent)] shrink-0"
      })), /*#__PURE__*/React.createElement("button", {
        onClick: e => {
          e.stopPropagation();
          startEdit(p);
        },
        title: "Rename",
        className: "text-[var(--text-faint)] hover:text-[var(--text)] px-1.5 h-7 grid place-items-center"
      }, /*#__PURE__*/React.createElement(IEdit, {
        size: 11
      })), /*#__PURE__*/React.createElement("button", {
        onClick: e => {
          e.stopPropagation();
          onDuplicate(p.id);
        },
        title: "Duplicate",
        className: "text-[var(--text-faint)] hover:text-[var(--text)] px-1.5 h-7 grid place-items-center"
      }, /*#__PURE__*/React.createElement(ILink, {
        size: 11
      })), /*#__PURE__*/React.createElement("button", {
        onClick: e => {
          e.stopPropagation();
          handleDelete(p);
        },
        title: "Delete",
        disabled: profiles.length <= 1,
        className: "text-[var(--text-faint)] hover:text-rose-300 disabled:text-[var(--text-faint)] disabled:cursor-not-allowed px-1.5 h-7 grid place-items-center"
      }, /*#__PURE__*/React.createElement(ITrash, {
        size: 11
      })));
    }), /*#__PURE__*/React.createElement("div", {
      className: "h-px bg-[var(--line)] my-1.5"
    }), /*#__PURE__*/React.createElement("button", {
      onClick: handleAdd,
      className: "w-full flex items-center gap-2 pl-2.5 pr-1.5 h-9 rounded-lg text-[var(--accent)] hover:bg-[var(--accent)]/10 transition-colors"
    }, /*#__PURE__*/React.createElement(IPlus, {
      size: 12
    }), /*#__PURE__*/React.createElement("span", {
      className: "font-display text-[12.5px] uppercase tracking-[0.14em]"
    }, "New profile"))));
  };

  /* ============================================================
     Top bar — Notion-style page header
     ============================================================ */
  const TopBar = ({
    profiles,
    activeId,
    onProfileChange,
    onRenameProfile,
    onAddProfile,
    onDuplicateProfile,
    onDeleteProfile,
    connected,
    connecting,
    onTogglePair,
    autoConnect,
    setAutoConnect,
    onOpenTheme,
    onOpenSettings,
    saveStatus
  }) => /*#__PURE__*/React.createElement("header", {
    className: "sticky top-0 z-40 bg-[var(--ink)]/70 backdrop-blur-xl border-b border-[var(--line)]"
  }, /*#__PURE__*/React.createElement("div", {
    className: "max-w-[1400px] mx-auto px-6 lg:px-10 h-14 flex items-center gap-3"
  }, /*#__PURE__*/React.createElement("div", {
    className: "flex items-center gap-3"
  }, /*#__PURE__*/React.createElement("img", {
    src: window.__resources && window.__resources.logo || "assets/logo.png",
    alt: "",
    className: "w-8 h-8 drop-shadow-[0_4px_14px_rgba(157,78,221,0.55)]"
  }), /*#__PURE__*/React.createElement("div", {
    className: "hidden md:block leading-tight"
  }, /*#__PURE__*/React.createElement("div", {
    className: "font-display text-[16px] font-bold tracking-[0.14em] text-[var(--text)]"
  }, "Aether"))), /*#__PURE__*/React.createElement("span", {
    className: "mx-3 h-5 w-px bg-[var(--line)]"
  }), /*#__PURE__*/React.createElement(ProfileDropdown, {
    profiles: profiles,
    activeId: activeId,
    onChange: onProfileChange,
    onRename: onRenameProfile,
    onAdd: onAddProfile,
    onDuplicate: onDuplicateProfile,
    onDelete: onDeleteProfile
  }), saveStatus && /*#__PURE__*/React.createElement("span", {
    className: `ml-2 font-mono text-[10px] uppercase tracking-[0.18em] transition-opacity
                          ${saveStatus === "saving" ? "text-[var(--text-faint)]" : saveStatus === "saved" ? "text-emerald-400/80" : "text-rose-400/80"}`
  }, saveStatus === "saving" ? "saving…" : saveStatus === "saved" ? "✓ saved" : "save failed"), /*#__PURE__*/React.createElement("div", {
    className: "ml-auto flex items-center gap-2"
  }, /*#__PURE__*/React.createElement("div", {
    className: "flex items-center gap-2 pl-2.5 pr-3 h-9 rounded-xl border border-[var(--line)]"
  }, /*#__PURE__*/React.createElement("span", {
    className: `relative inline-block w-1.5 h-1.5 rounded-full pulse-ring ${connected ? "bg-[var(--good)] text-[var(--good)]" : "bg-[var(--text-faint)] text-[var(--text-faint)]"}`
  }), /*#__PURE__*/React.createElement("span", {
    className: "font-display text-[12.5px] tracking-[0.04em] text-[var(--text)]"
  }, "WIN 60 HE"), /*#__PURE__*/React.createElement("span", {
    className: `font-mono text-[9.5px] uppercase tracking-[0.2em] ml-1 ${connected ? "text-[var(--good)]/85" : "text-[var(--text-faint)]"}`
  }, connected ? "Linked" : "Offline")), /*#__PURE__*/React.createElement("label", {
    className: "flex items-center gap-1.5 pl-2 pr-2.5 h-9 rounded-xl border border-[var(--line)] cursor-pointer select-none",
    title: "Connect to the keyboard automatically when the app opens"
  }, /*#__PURE__*/React.createElement("span", {
    onClick: () => setAutoConnect(!autoConnect),
    className: `w-3.5 h-3.5 rounded border grid place-items-center transition
                            ${autoConnect ? "border-[var(--accent)] bg-[var(--accent)]/20" : "border-[var(--line)] bg-white/[0.02]"}`
  }, autoConnect && /*#__PURE__*/React.createElement(ICheck, {
    size: 9,
    className: "text-[var(--accent)]"
  })), /*#__PURE__*/React.createElement("span", {
    className: "font-display text-[10px] uppercase tracking-[0.16em] text-[var(--text-dim)]"
  }, "Auto")), /*#__PURE__*/React.createElement("button", {
    onClick: onOpenTheme,
    className: "flex items-center gap-2 pl-2.5 pr-3 h-9 rounded-xl border border-[var(--line)] text-[var(--text-dim)] hover:text-[var(--text)] hover:border-[color-mix(in_srgb,var(--accent)_30%,transparent)] transition-colors"
  }, /*#__PURE__*/React.createElement("span", {
    className: "w-3.5 h-3.5 rounded-full ring-1 ring-white/15",
    style: {
      background: "var(--accent-gradient, var(--accent))"
    }
  }), /*#__PURE__*/React.createElement("span", {
    className: "font-display text-[12px] uppercase tracking-[0.16em]"
  }, "Theme")), /*#__PURE__*/React.createElement("button", {
    onClick: onTogglePair,
    disabled: connecting,
    className: `flex items-center gap-2 pl-2.5 pr-3 h-9 rounded-xl border transition-all disabled:opacity-60
                      ${connected ? "border-emerald-400/30 bg-emerald-500/10 text-emerald-200 hover:bg-emerald-500/15" : "border-[var(--accent)]/40 bg-[var(--accent)]/12 text-[var(--accent)] hover:bg-[var(--accent)]/20"}`
  }, connected ? /*#__PURE__*/React.createElement(IPower, {
    size: 13
  }) : /*#__PURE__*/React.createElement(IPlug, {
    size: 13
  }), /*#__PURE__*/React.createElement("span", {
    className: "font-display text-[12px] uppercase tracking-[0.16em]"
  }, connecting ? "…" : connected ? "Connected" : "Pair")), /*#__PURE__*/React.createElement("button", {
    title: "Settings",
    onClick: onOpenSettings,
    className: "w-9 h-9 rounded-xl border border-[var(--line)] text-[var(--text-dim)] hover:text-[var(--text)] hover:border-[color-mix(in_srgb,var(--accent)_30%,transparent)] grid place-items-center transition-colors"
  }, /*#__PURE__*/React.createElement(ISettings, {
    size: 14
  })))));

  /* ============================================================
     Segmented pill nav
     ============================================================ */
  const SectionNav = ({
    section,
    setSection
  }) => /*#__PURE__*/React.createElement("div", {
    className: "flex justify-center"
  }, /*#__PURE__*/React.createElement("div", {
    className: "inline-flex gap-1 p-1 rounded-2xl border border-[var(--line)] backdrop-blur-md"
  }, NAV.map(n => {
    const active = section === n.id;
    return /*#__PURE__*/React.createElement("button", {
      key: n.id,
      onClick: () => setSection(n.id),
      className: `relative flex items-center gap-2 px-4 h-9 rounded-xl font-display text-[12px] uppercase tracking-[0.18em] transition-all
                        ${active ? "pill-active" : "text-[var(--text-dim)] hover:text-[var(--text)] hover:bg-white/[0.03]"}`
    }, /*#__PURE__*/React.createElement("span", {
      className: active ? "text-[var(--accent)]" : ""
    }, n.icon), n.label);
  })));

  /* ============================================================
     Hero — keyboard preview card
     ============================================================ */
  const HeroCard = ({
    children,
    badge,
    breadcrumb
  }) => /*#__PURE__*/React.createElement("section", {
    className: "surface rounded-3xl px-6 lg:px-10 py-7 relative overflow-hidden"
  }, /*#__PURE__*/React.createElement("div", {
    "aria-hidden": true,
    className: "absolute -top-32 left-1/2 -translate-x-1/2 w-[820px] h-[420px] rounded-[50%] opacity-30 pointer-events-none blur-3xl",
    style: {
      background: "var(--accent-gradient, var(--accent))"
    }
  }), /*#__PURE__*/React.createElement("div", {
    className: "relative"
  }, /*#__PURE__*/React.createElement("div", {
    className: "flex items-center justify-between mb-5"
  }, /*#__PURE__*/React.createElement("div", {
    className: "font-mono text-[10px] uppercase tracking-[0.28em] text-[var(--text-faint)]"
  }, breadcrumb), badge), children));

  /* ============================================================
     App
     ============================================================ */
  // Startup update gate: first-run opt-out prompt + the auto-install overlay.
  // Driven by App's `updGate` state machine (idle | firstrun | updating | done | error).
  function UpdateGate({
    gate,
    onChoose,
    onDismiss,
    onRetry
  }) {
    if (!gate || gate.phase === "idle") return null;
    // Above the setup wizard (zIndex 9999): on a true first run the update
    // decision is asked first, then dismisses to reveal onboarding underneath.
    const backdrop = "fixed inset-0 z-[10000] flex items-center justify-center bg-black/60 backdrop-blur-sm";
    const card = "w-[430px] max-w-[92vw] rounded-2xl border border-[var(--line)] bg-[#0b1016] shadow-2xl p-5";
    const btnPrimary = "px-3 h-9 rounded-md border border-[var(--accent)]/40 bg-[var(--accent)]/15 text-[var(--accent)] font-display text-[10.5px] uppercase tracking-[0.16em] hover:bg-[var(--accent)]/25";
    const btnGhost = "px-3 h-9 rounded-md border border-[var(--line)] bg-white/[0.02] text-[var(--text)] font-display text-[10.5px] uppercase tracking-[0.16em] hover:border-[color-mix(in_srgb,var(--accent)_30%,transparent)]";
    if (gate.phase === "firstrun") {
      return /*#__PURE__*/React.createElement("div", {
        className: backdrop
      }, /*#__PURE__*/React.createElement("div", {
        className: card
      }, /*#__PURE__*/React.createElement("div", {
        className: "font-display text-[14px] uppercase tracking-[0.16em] text-[var(--text)]"
      }, "Keep Aether up to date?"), /*#__PURE__*/React.createElement("div", {
        className: "text-[12.5px] text-[var(--text-dim)] mt-2 leading-relaxed"
      }, "Aether can install new releases automatically when you open it. You can change this any time in Settings."), /*#__PURE__*/React.createElement("div", {
        className: "mt-4 flex gap-2"
      }, /*#__PURE__*/React.createElement("button", {
        onClick: () => onChoose(true),
        className: btnPrimary
      }, "Yes, auto-update"), /*#__PURE__*/React.createElement("button", {
        onClick: () => onChoose(false),
        className: btnGhost
      }, "No, I'll check manually"))));
    }
    const dismissable = gate.phase === "done" || gate.phase === "error";
    return /*#__PURE__*/React.createElement("div", {
      className: backdrop
    }, /*#__PURE__*/React.createElement("div", {
      className: card
    }, /*#__PURE__*/React.createElement("div", {
      className: "font-display text-[14px] uppercase tracking-[0.16em] text-[var(--text)]"
    }, gate.phase === "error" ? "Update error" : "Updating Aether"), /*#__PURE__*/React.createElement("div", {
      className: `text-[12.5px] mt-2 leading-relaxed ${gate.phase === "error" ? "text-rose-300/90" : "text-[var(--text-dim)]"}`
    }, gate.msg || "Working…"), gate.phase === "updating" && /*#__PURE__*/React.createElement("div", {
      className: "mt-3 h-1 rounded-full bg-white/[0.06] overflow-hidden"
    }, /*#__PURE__*/React.createElement("div", {
      className: "h-full bg-[var(--accent)]/70 animate-pulse",
      style: {
        width: "40%"
      }
    })), dismissable && /*#__PURE__*/React.createElement("div", {
      className: "mt-4 flex justify-end gap-2"
    }, gate.retry && onRetry && /*#__PURE__*/React.createElement("button", {
      onClick: onRetry,
      className: btnPrimary
    }, "Try again"), /*#__PURE__*/React.createElement("button", {
      onClick: onDismiss,
      className: btnGhost
    }, gate.phase === "done" ? "OK" : "Dismiss"))));
  }
  function App() {
    const [theme, setTheme] = useTheme();
    const [themeOpen, setThemeOpen] = useState(false);
    // First-run setup wizard: open until the user finishes/skips it once.
    const [wizardOpen, setWizardOpen] = useState(() => {
      try {
        return localStorage.getItem("aether-setup-done") !== "1";
      } catch {
        return false;
      }
    });
    const closeWizard = () => {
      try {
        localStorage.setItem("aether-setup-done", "1");
      } catch {}
      setWizardOpen(false);
    };
    const [submitOpen, setSubmitOpen] = useState(false);

    // ---- auto-update on launch (first-run opt-out) ----
    // On mount, read the persisted preference: null -> first-run prompt; true ->
    // silently check and auto-install; false -> nothing. The updating overlay only
    // appears once an update is confirmed, so there is no flash when up to date.
    const [updGate, setUpdGate] = useState({
      phase: "idle",
      info: null,
      msg: ""
    });
    const updRan = useRef(false);
    const dismissUpdate = () => setUpdGate({
      phase: "idle",
      info: null,
      msg: ""
    });
    // `manual` is true only when the user asked (the Try again button below):
    // the launch-time flow never passes it, so it never retries a failed install.
    const runUpdateFlow = async (api, showChecking, manual) => {
      if (showChecking) setUpdGate({
        phase: "updating",
        info: null,
        msg: "Checking for updates…"
      });
      let chk;
      try {
        chk = await api.check_update();
      } catch {
        if (showChecking) dismissUpdate();
        return;
      }
      if (!chk || !chk.ok || !chk.update) {
        if (showChecking) dismissUpdate();
        return;
      }
      setUpdGate({
        phase: "updating",
        info: chk,
        msg: `Updating Aether to v${chk.latest}…`
      });
      // Poll download progress so the launch overlay reports movement rather than
      // sitting on one line for a ~20 MB download.
      let poll = null;
      if (api.update_progress) {
        poll = setInterval(async () => {
          try {
            const p = await api.update_progress();
            if (!p?.ok) return;
            const mb = n => (n / 1048576).toFixed(1);
            if (p.phase === "downloading" && p.total) {
              setUpdGate(g => g.phase === "updating" ? {
                ...g,
                msg: `Downloading v${chk.latest}… ${p.pct}%  (${mb(p.done)} / ${mb(p.total)} MB)`
              } : g);
            } else if (p.phase === "verified") {
              setUpdGate(g => g.phase === "updating" ? {
                ...g,
                msg: "Verifying download…"
              } : g);
            }
          } catch {}
        }, 400);
      }
      const stopPoll = () => {
        if (poll) {
          clearInterval(poll);
          poll = null;
        }
      };
      try {
        const r = await api.apply_update(chk.asset_url, chk.asset_name, chk.asset_size, chk.asset_sha256, !!manual);
        stopPoll();
        if (!r || !r.ok) {
          setUpdGate({
            phase: "error",
            info: chk,
            msg: r?.error || "update failed"
          });
          return;
        }
        if (r.quit) setUpdGate({
          phase: "done",
          info: chk,
          msg: "Installer launched — Aether will close and reopen."
        });else if (r.restart) setUpdGate({
          phase: "done",
          info: chk,
          msg: "Update installed — quit and reopen Aether to apply it."
        });else setUpdGate({
          phase: "done",
          info: chk,
          // Skipped because this version failed to install before:
          // nothing was downloaded, and a click may retry it.
          retry: r.action === "skipped" && !!r.manual,
          msg: window.AetherSections.updateDownloadedText(r, "Downloaded.")
        });
      } catch (e) {
        stopPoll();
        setUpdGate({
          phase: "error",
          info: chk,
          msg: String(e)
        });
      }
    };
    const retryUpdate = () => {
      const api = getApi();
      if (api) runUpdateFlow(api, true, true);
    };
    const chooseAutoUpdate = async yes => {
      const api = getApi();
      try {
        await api?.set_auto_update?.(yes);
      } catch {}
      if (yes) await runUpdateFlow(api, true);else dismissUpdate();
    };
    useEffect(() => {
      let tries = 0,
        timer = null;
      const run = async () => {
        const api = getApi();
        if (!api?.get_auto_update) {
          if (tries++ < 40) timer = setTimeout(run, 200);
          return;
        }
        if (updRan.current) return;
        updRan.current = true;
        let pref;
        try {
          const r = await api.get_auto_update();
          pref = r && r.autoUpdate;
        } catch {
          return;
        }
        if (pref === null || pref === undefined) setUpdGate({
          phase: "firstrun",
          info: null,
          msg: ""
        });else if (pref === true) runUpdateFlow(api, false);
      };
      run();
      return () => {
        if (timer) clearTimeout(timer);
      };
    }, []);

    // User zoom multiplier (top-bar − / % / + control), on top of the auto-fit.
    const [uiZoom, setUiZoom] = useState(() => {
      const v = parseFloat(localStorage.getItem("aether-zoom"));
      return v > 0 ? v : 1;
    });
    useEffect(() => {
      try {
        localStorage.setItem("aether-zoom", String(uiZoom));
      } catch {}
    }, [uiZoom]);

    // Scale only the WORKSPACE (widgets) to the window — the top bar stays fixed.
    // CSS `zoom` (not transform) scales the coordinate system itself, so widget
    // drag/resize pointer math stays correct. Fit the design canvas to the area
    // below the top bar, then apply the user's zoom multiplier.
    useEffect(() => {
      const DESIGN_W = 1480,
        DESIGN_H = 900,
        TOPBAR = 64;
      const fit = () => {
        const base = Math.min(window.innerWidth / DESIGN_W, (window.innerHeight - TOPBAR) / DESIGN_H);
        const el = document.getElementById("desktop-main");
        if (el) el.style.setProperty("--ws-zoom", String(Math.max(0.4, Math.min(base * uiZoom, 2.4))));
      };
      fit();
      window.addEventListener("resize", fit);
      return () => window.removeEventListener("resize", fit);
    }, [uiZoom]);

    // Ctrl + mouse wheel over the workspace zooms in/out.
    useEffect(() => {
      const el = document.getElementById("desktop-main");
      if (!el) return;
      const onWheel = e => {
        if (!e.ctrlKey) return;
        e.preventDefault();
        const step = e.deltaY < 0 ? 0.08 : -0.08;
        setUiZoom(z => Math.max(0.5, Math.min(2, +(z + step).toFixed(2))));
      };
      el.addEventListener("wheel", onWheel, {
        passive: false
      });
      return () => el.removeEventListener("wheel", onWheel);
    }, []);

    // Connection is OFF until the user pairs (or auto-connect is enabled).
    const [connected, setConnected] = useState(false);
    const [connecting, setConnecting] = useState(false);
    const [autoConnect, setAutoConnect] = useState(() => {
      // ON unless the user turned it off ("0"). Without it, a board that
      // re-enumerates (replug, Poll Rate) is never reconnected.
      try {
        return localStorage.getItem("aether-autoconnect") !== "0";
      } catch {
        return true;
      }
    });
    // Dashboard is the landing tab. A remembered tab (globals.section) still
    // wins, except once: settings written before the Dashboard existed lack
    // globals.dashboardIntro, so the first launch after the update lands here.
    const [section, setSection] = useState("dashboard");
    const [bridgeTick, setBridgeTick] = useState(0); // the bridge can arrive after first paint (pywebviewready)
    useEffect(() => {
      const onReady = () => setBridgeTick(n => n + 1);
      window.addEventListener("pywebviewready", onReady);
      return () => window.removeEventListener("pywebviewready", onReady);
    }, []);

    // ---- board awareness (additive; single-board path unchanged) --------------
    // `board` mirrors get_board().active; `boardRoster` mirrors list_boards().boards
    // (each entry carries live `connected` / `active` flags). Stays null/[] when
    // the bridge is absent, which renders exactly the pre-board-awareness UI.
    const [board, setBoard] = useState(null);
    const [boardRoster, setBoardRoster] = useState([]);
    const [boardSwitching, setBoardSwitching] = useState(false);
    // Honest-failure notices: [{id, feature, msg}] fed by the apiCall unsupported tap.
    const [boardNotices, setBoardNotices] = useState([]);

    // Dynamic profile list + the currently active id.
    const [profiles, setProfiles] = useState([{
      ...SEED_PROFILE
    }]);
    const [activeId, setActiveId] = useState(SEED_PROFILE.id);
    // The big "is settings ready to start saving" flag. Stays true (= block saves)
    // until the first hydration attempt finishes, success or fail.
    const [hydrated, setHydrated] = useState(false);
    const [saveStatus, setSaveStatus] = useState(null); // null | "saving" | "saved" | "error"

    const [layer, setLayer] = useState("default");

    // Empty by default. Actuation/dead-band changes are only sent for the
    // selected keys; with nothing selected they're a no-op (use "Select All" to
    // hit every key) so the whole board is never overwritten by accident.
    const [selectedKeys, setSelectedKeys] = useState(() => new Set());
    const [actuation, setActuation] = useState(1.70);
    const [rtPress, setRtPress] = useState(0.05);
    const [rtRelease, setRtRelease] = useState(0.05);
    const [rtEnabled, setRtEnabled] = useState(false);
    const [polling, setPolling] = useState(8);
    const [travelTest, setTravelTest] = useState(false);
    const [liveDepths, setLiveDepths] = useState(null); // real per-key travel (mm)
    const [lightFrame, setLightFrame] = useState(null); // live effect frame {code:[r,g,b]}
    const [calibrating, setCalibrating] = useState(false);
    const [calibratedKeys, setCalibratedKeys] = useState(() => new Set()); // codes confirmed calibrated by firmware
    const [lightNonce, setLightNonce] = useState(0); // bump to force-resend lighting (e.g. after calibration)
    const [deadTop, setDeadTop] = useState(0.04);
    const [deadBottom, setDeadBottom] = useState(0.05);
    const [switchId, setSwitchId] = useState("hm1");
    // Per-key actuation as the firmware actually stores it. Populated by reading
    // the device on connect and after every Apply so the board renders each key
    // with its own value instead of mirroring the global slider everywhere.
    const [perKeyActuation, setPerKeyActuation] = useState({});
    // Per-key trigger mode + stored RT pair from the same read-back
    // ({code: {mode, travel_mm, rt_press_mm, rt_release_mm}}; boards whose
    // driver cannot report it leave this empty).
    const [perKeyTrigger, setPerKeyTrigger] = useState({});

    // Gamepad: virtual-pad capture + key→control mappings.
    const DEFAULT_PAD_MAP = [{
      key: "A",
      axis: "LX",
      direction: -1,
      threshold_mm: 1.5
    }, {
      key: "D",
      axis: "LX",
      direction: 1,
      threshold_mm: 1.5
    }, {
      key: "W",
      axis: "RT",
      direction: 1,
      threshold_mm: 1.5
    }, {
      key: "S",
      axis: "LT",
      direction: 1,
      threshold_mm: 1.5
    }, {
      key: "Space",
      axis: "BTN_A",
      direction: 1,
      threshold_mm: 1.0
    }];
    // Seeded synchronously from the launch URL (#...&pf=darwin) so a section the
    // platform cannot support never renders even once; platform_info then confirms
    // it over the bridge. null = genuinely unknown (opened outside the webview).
    const [padSupported, setPadSupported] = useState(PLATFORM_HINT_PAD);
    const [gamepadOn, setGamepadOn] = useState(false);
    const [gamepadMap, setGamepadMap] = useState(DEFAULT_PAD_MAP);

    // Out-of-the-box: RGB radar (user pref).
    const [colors, setColors] = useState(["#ff0040", "#ff8a00", "#ffd400", "#1eff7a", "#00b7ff", "#9d4edd"]);
    const [bgColor, setBgColor] = useState("#000000");
    const [perKeyColors, setPerKeyColors] = useState({});
    const [zones, setZones] = useState([]); // effect zones for Custom mode
    const [pattern, setPattern] = useState("radar");
    const [brightness, setBrightness] = useState(100);
    const [speed, setSpeed] = useState(60);
    const [power, setPower] = useState(true);
    const [fullColor, setFullColor] = useState(false); // rainbow / full-spectrum
    const [direction, setDirection] = useState(0); // 0→ 1← 2↑ 3↓
    const [striOrient, setStriOrient] = useState("v"); // striation: v|h|both
    const [bgBright, setBgBright] = useState(100); // background brightness %

    // (The SOCD "switch hotkey" toggle and global SOCD mode were saved but
    // never sent anywhere, so they are gone. Old settings.json profiles that
    // still carry hotkeyEnabled / socdMode load fine: applyState ignores
    // unknown keys. Each pair's own "Model" is what the keyboard uses.)
    // SOCD profiles live here (not inside SOCDSection) so they persist + save.
    const [socdProfiles, setSocdProfiles] = useState([{
      id: "SOCD1",
      k1: "A",
      k2: "D",
      mode: 1,
      active: true
    }, {
      id: "SOCD2",
      k1: "W",
      k2: "S",
      mode: 1
    }]);
    const [socdActive, setSocdActive] = useState("SOCD1");

    // ---- per-profile persistence ----------------------------------------------
    // applyingRef blocks the save effect while we hydrate (mount OR profile
    // switch). Starts true so the very first render doesn't clobber the file
    // before load_settings has a chance to run.
    const applyingRef = useRef(true);
    const collectState = () => ({
      pattern,
      colors,
      bgColor,
      brightness,
      speed,
      power,
      fullColor,
      direction,
      striOrient,
      bgBright,
      perKeyColors,
      zones,
      actuation,
      rtPress,
      rtRelease,
      rtEnabled,
      polling,
      deadTop,
      deadBottom,
      switchId,
      socdProfiles,
      socdActive,
      socdRev: SOCD_REV,
      layer,
      gamepadMap
    });
    const applyState = s => {
      if (!s) return;
      // A profile, backup or wizard import written before the SOCD renumbering.
      s = migrateSocdState(s);
      applyingRef.current = true;
      const set = (v, fn) => {
        if (v !== undefined) fn(v);
      };
      set(s.pattern, setPattern);
      set(s.colors, setColors);
      set(s.bgColor, setBgColor);
      set(s.brightness, setBrightness);
      set(s.speed, setSpeed);
      set(s.power, setPower);
      set(s.fullColor, setFullColor);
      set(s.direction, setDirection);
      set(s.bgBright, setBgBright);
      set(s.striOrient, setStriOrient);
      set(s.perKeyColors, setPerKeyColors);
      set(s.zones, setZones);
      set(s.actuation, setActuation);
      set(s.rtPress, setRtPress);
      set(s.rtRelease, setRtRelease);
      set(s.rtEnabled, setRtEnabled);
      set(s.polling, setPolling);
      set(s.deadTop, setDeadTop);
      set(s.deadBottom, setDeadBottom);
      set(s.switchId, setSwitchId);
      set(s.socdProfiles, setSocdProfiles);
      set(s.socdActive, setSocdActive);
      set(s.layer, setLayer);
      set(s.gamepadMap, setGamepadMap);
      setTimeout(() => {
        applyingRef.current = false;
      }, 80);
    };

    // Hydrate from settings.json once the pywebview bridge is ready. We poll
    // because Edge WebView2 sometimes mounts the bridge after first render, and
    // a one-shot load misses the window — which is the bug that made nothing
    // ever persist.
    useEffect(() => {
      let cancelled = false;
      const tryLoad = async (attempt = 0) => {
        if (cancelled) return;
        if (!window.pywebview?.api?.load_settings) {
          if (attempt < 50) setTimeout(() => tryLoad(attempt + 1), 100);else {
            applyingRef.current = false;
            setHydrated(true);
          }
          return;
        }
        try {
          const r = await window.pywebview.api.load_settings();
          if (cancelled) return;
          const migrated = r && r.ok ? migrateSettings(r.settings) : null;
          if (migrated && migrated.profiles && migrated.profiles.length) {
            setProfiles(migrated.profiles);
            const aid = migrated.activeProfile && migrated.profiles.find(p => p.id === migrated.activeProfile) ? migrated.activeProfile : migrated.profiles[0].id;
            setActiveId(aid);
            const active = migrated.profiles.find(p => p.id === aid);
            if (active?.state) applyState(active.state);
            if (migrated.globals?.autoConnect !== undefined) setAutoConnect(!!migrated.globals.autoConnect);
            if (migrated.globals?.section && migrated.globals?.dashboardIntro) setSection(migrated.globals.section === "other" ? "settings" : migrated.globals.section);
          }
        } catch {}
        setTimeout(() => {
          applyingRef.current = false;
          setHydrated(true);
        }, 100);
      };
      tryLoad();
      return () => {
        cancelled = true;
      };
    }, []);

    // Mirror the live state into the active profile's `state` slot whenever
    // anything changes — but only after hydration. Saves immediately (no
    // debounce) because Python json.dump is microseconds and a close-too-fast
    // window was a real source of "settings didn't persist". A tiny 120ms debounce
    // coalesces bursts (sliders) without risking lost writes on quick exits.
    const saveTimer = useRef(null);
    useEffect(() => {
      if (!hydrated || applyingRef.current) return;
      const state = collectState();
      setProfiles(ps => {
        const next = ps.map(p => p.id === activeId ? {
          ...p,
          state
        } : p);
        // Persist the whole blob (profiles + active id + globals).
        clearTimeout(saveTimer.current);
        saveTimer.current = setTimeout(() => {
          if (!window.pywebview?.api?.save_settings) return;
          setSaveStatus("saving");
          const blob = {
            profiles: next,
            activeProfile: activeId,
            globals: {
              autoConnect,
              section,
              dashboardIntro: true
            }
          };
          Promise.resolve(window.pywebview.api.save_settings(blob)).then(r => {
            setSaveStatus(r && r.ok ? "saved" : "error");
            setTimeout(() => setSaveStatus(null), 1400);
          }).catch(() => {
            setSaveStatus("error");
            setTimeout(() => setSaveStatus(null), 1400);
          });
        }, 120);
        return next;
      });
    }, [hydrated, activeId, pattern, colors, bgColor, brightness, speed, power, fullColor, direction, striOrient, bgBright, perKeyColors, zones, actuation, rtPress, rtRelease, rtEnabled, polling, deadTop, deadBottom, switchId, socdProfiles, socdActive, layer, gamepadMap, autoConnect, section]);

    // Force a synchronous flush before the window closes / page unloads, so the
    // 120ms debounce never costs us the last edit.
    useEffect(() => {
      const flush = () => {
        if (!window.pywebview?.api?.save_settings || !hydrated) return;
        const state = collectState();
        const ps = profiles.map(p => p.id === activeId ? {
          ...p,
          state
        } : p);
        try {
          window.pywebview.api.save_settings({
            profiles: ps,
            activeProfile: activeId,
            globals: {
              autoConnect,
              section,
              dashboardIntro: true
            }
          });
        } catch {}
      };
      window.addEventListener("beforeunload", flush);
      window.addEventListener("pagehide", flush);
      return () => {
        window.removeEventListener("beforeunload", flush);
        window.removeEventListener("pagehide", flush);
      };
    });

    // ---- profile management actions -------------------------------------------
    const switchProfile = id => {
      if (id === activeId) return;
      const p = profiles.find(x => x.id === id);
      if (!p) return;
      setActiveId(id);
      applyState(p.state || {});
    };
    const renameProfile = (id, name) => {
      setProfiles(ps => ps.map(p => p.id === id ? {
        ...p,
        name
      } : p));
    };
    const addProfile = (name, duplicateCurrent = false) => {
      const newId = "p_" + Date.now().toString(36);
      const seed = duplicateCurrent ? collectState() : {};
      setProfiles(ps => [...ps, {
        id: newId,
        name: name || `Profile ${ps.length + 1}`,
        state: seed
      }]);
      // Switch to it; if duplicating we already have the right state in memory.
      setActiveId(newId);
      if (!duplicateCurrent) applyState({});
    };
    const duplicateProfile = id => {
      const src = profiles.find(p => p.id === id);
      if (!src) return;
      const newId = "p_" + Date.now().toString(36);
      setProfiles(ps => [...ps, {
        id: newId,
        name: `${src.name} (copy)`,
        state: JSON.parse(JSON.stringify(src.state || {}))
      }]);
    };
    const deleteProfile = id => {
      if (profiles.length <= 1) return;
      const remain = profiles.filter(p => p.id !== id);
      setProfiles(remain);
      if (activeId === id) {
        setActiveId(remain[0].id);
        applyState(remain[0].state || {});
      }
    };
    const keyboardMode = section === "actuation" ? "actuation" : section === "lighting" ? "lighting" : section === "socd" ? "socd" : "keymap";
    const ledMap = useMemo(() => {
      if (section !== "lighting") return {};
      const m = {};
      // Effect color depends on pattern. For "static" all keys = colors[0].
      // For others we cycle palette across keys. bgColor underlies un-effect keys.
      // COLOR HONESTY: previewSimColor (workspaces/lighting.jsx, shared with the
      // verification harness) knows that a mode dispatching to the BOARD's
      // firmware only ever receives colors[0] + bgColor — so the schematic must
      // not scatter the rest of the palette (the out-of-the-box seed above
      // contains #ffd400: that is the literal yellow that appeared inside a
      // purple firmware twinkle over white). For legacy grid ids on host-engine
      // boards (the shipped Win60 surface) and when the helper is missing, the
      // inline sim below is byte-identical to the previous shipped code.
      const LBH = window.AetherWorkspaces && window.AetherWorkspaces.LIGHTING_BOARD;
      const bl = board && board.lighting || null;
      window.AetherKeyboard.KB_ROWS.flat().forEach(([_, __, code], idx) => {
        if (!power) {
          m[code] = "#000000";
          return;
        } // lights off: a dark board
        if (perKeyColors[code]) {
          m[code] = perKeyColors[code];
          return;
        }
        if (LBH && LBH.previewSimColor) {
          m[code] = LBH.previewSimColor(bl, {
            pattern,
            colors,
            bgColor
          }, idx);
          return;
        }
        if (pattern === "static") {
          m[code] = colors[0];
          return;
        }
        // Simulated effect: every nth key gets an effect color, rest = bg
        const hit = idx % 6 === 0 || colors.length === 1;
        m[code] = hit ? colors[idx % colors.length] : bgColor;
      });
      return m;
    }, [section, colors, bgColor, perKeyColors, pattern, board, power]);
    const selectedKey = useMemo(() => Array.from(selectedKeys)[0] || null, [selectedKeys]);

    /* ===== HID bridge: handlers ===== */
    // Set by a manual disconnect: the watchdog must not reconnect until the user
    // connects again or re-ticks Auto. Not persisted, so a restart clears it.
    const userDisconnected = useRef(false);
    useEffect(() => {
      if (autoConnect) userDisconnected.current = false;
    }, [autoConnect]);

    // Pair button -> real connect / disconnect.
    const togglePair = () => {
      if (connecting) return;
      setConnecting(true);
      if (connected) {
        userDisconnected.current = true;
        apiCall("disconnect").then(() => {
          setConnected(false);
          setLiveDepths(null);
        }).finally(() => setConnecting(false));
      } else {
        userDisconnected.current = false;
        apiCall("connect").then(r => setConnected(!!(r && r.ok))).finally(() => setConnecting(false));
      }
    };

    /* ===== board awareness: fetch, switch, honest failures ===== */
    // Refresh the active board + the live roster. Safe no-op without a bridge.
    // Both setters dedupe by content: the bridge hands back a fresh object on
    // every poll, and swapping identity for identical data would re-render the
    // whole App (ctx is rebuilt from `board`) every 5 s for nothing.
    const sameJson = (a, b) => JSON.stringify(a) === JSON.stringify(b);
    // The on-screen keyboard follows the active board's physical layout.
    useEffect(() => {
      const KBm = window.AetherKeyboard;
      if (KBm && KBm.setLayout) KBm.setLayout(board && board.uiLayout || "60");
    }, [board && board.uiLayout]);
    const refreshBoards = async () => {
      try {
        const g = await apiCall("get_board");
        if (g && g.active !== undefined) {
          const next = g.active || null;
          setBoard(prev => sameJson(prev, next) ? prev : next);
        }
        const l = await apiCall("list_boards");
        if (l && l.ok && Array.isArray(l.boards)) setBoardRoster(prev => sameJson(prev, l.boards) ? prev : l.boards);
      } catch {}
    };

    // Fetch once when the bridge comes up, then poll slowly so plugging in a
    // second board (or pulling one) updates the picker without a restart.
    // Skipped while the window is hidden/minimised: each tick is two bridge
    // calls and a hid.enumerate() on the Python side.
    useEffect(() => {
      let alive = true,
        timer = null,
        iv = null,
        tries = 0;
      const boot = () => {
        if (!alive) return;
        if (!getApi()) {
          if (tries++ < 50) timer = setTimeout(boot, 200);
          return;
        }
        refreshBoards();
        // One-shot: whether this OS can host a virtual gamepad at all. Uses
        // platform_info, NOT gamepad_status: the latter probes ViGEmBus, which
        // constructs a real pad on Windows, and shell chrome must not do that.
        // `gamepad_platform` (can this OS EVER have a pad), not
        // `gamepad_supported` (is a backend loaded right now): Windows/Linux
        // without vgamepad/evdev must keep the tab, it holds the install steps.
        apiCall("platform_info").then(p => {
          if (alive && p && p.ok && typeof p.gamepad_platform === "boolean") setPadSupported(p.gamepad_platform);
        }).catch(() => {});
        iv = setInterval(() => {
          if (alive && !document.hidden) refreshBoards();
        }, 5000);
      };
      boot();
      return () => {
        alive = false;
        if (timer) clearTimeout(timer);
        if (iv) clearInterval(iv);
      };
    }, []);

    // Explicit board switch: select_board tears down the Python session and
    // rebinds device + driver + keymap; mirror that teardown in UI state, then
    // reconnect to the newly selected board. Only ever runs from the picker —
    // a single-board machine can never reach this code path.
    const selectBoard = async slug => {
      if (boardSwitching) return {
        ok: false,
        error: "switch in progress"
      };
      setBoardSwitching(true);
      try {
        const r = await apiCall("select_board", slug);
        if (!r || !r.ok) return r || {
          ok: false,
          error: "select_board failed"
        };
        userDisconnected.current = false; // picking a board asks to connect to it
        setConnected(false);
        setLiveDepths(null);
        setLightFrame(null);
        setTravelTest(section === "actuation");
        setCalibrating(false);
        setCalibratedKeys(new Set());
        setPerKeyActuation({});
        setPerKeyTrigger({});
        setGamepadOn(false);
        if (r.active) setBoard(r.active);
        const c = await apiCall("connect");
        setConnected(!!(c && c.ok));
        await refreshBoards();
        return r;
      } finally {
        setBoardSwitching(false);
      }
    };

    // Surface {unsupported:true} results (backend capability gate) as visible,
    // auto-expiring notices with the backend's own reason string.
    useEffect(() => {
      const onUnsupported = (name, res) => {
        // Prefer the backend's reason; fall back to the feature name, never the
        // raw api method name, so the notice reads like the rest of the app.
        const msg = res && res.error || `${res && res.feature || name} is not supported on this board`;
        const id = Date.now() + Math.random();
        setBoardNotices(ns => ns.some(n => n.msg === msg) ? ns : [...ns.slice(-3), {
          id,
          feature: res && res.feature,
          msg
        }]);
        setTimeout(() => setBoardNotices(ns => ns.filter(n => n.id !== id)), 6000);
      };
      unsupportedListeners.add(onUnsupported);
      return () => unsupportedListeners.delete(onUnsupported);
    }, []);
    const dismissBoardNotice = id => setBoardNotices(ns => ns.filter(n => n.id !== id));
    // Same toast pipe for failures that are not capability gates (a write the
    // board refused, a link that dropped mid-apply). `label` replaces the
    // "Not supported" tag.
    const pushNotice = (msg, {
      label = "Failed",
      feature = null,
      ms = 6000
    } = {}) => {
      if (!msg) return;
      const id = Date.now() + Math.random();
      setBoardNotices(ns => ns.some(n => n.msg === msg) ? ns : [...ns.slice(-3), {
        id,
        feature,
        label,
        msg
      }]);
      setTimeout(() => setBoardNotices(ns => ns.filter(n => n.id !== id)), ms);
    };

    // Keep the active-board snapshot fresh across connect/disconnect (the 5s
    // roster poll would catch it anyway; this just makes it immediate).
    useEffect(() => {
      if (getApi()) refreshBoards();
    }, [connected]);

    // The capability context value — the locked contract for the next wave
    // (shape documented in components/board-context.jsx). Also exposed to the
    // current widget files as ctx.board.
    const boardCtx = makeBoardContextValue ? makeBoardContextValue({
      board,
      roster: boardRoster,
      selectBoard,
      refreshBoards,
      switching: boardSwitching
    }) : null;

    // Polling change restarts the board, so only ever send it on an explicit click.
    // The backend follows the board through the restart (drop off USB, come
    // back, reopen, restore readers/gamepad) and only then returns, so the UI
    // shows "restarting keyboard" and goes Offline for the span: the watchdog
    // stands aside (restartingRef), and the false -> true flip of `connected`
    // re-sends the lighting effect and re-opens Travel Test like any reconnect.
    const [pollRestarting, setPollRestarting] = useState(false);
    const restartingRef = useRef(false);
    const handleSetPolling = async p => {
      if (restartingRef.current) return;
      if (!connected) {
        setPolling(p);
        return;
      }
      restartingRef.current = true;
      setPollRestarting(true);
      // Offline for the restart: every effect that talks to the board is gated
      // on `connected`, so nothing is sent into the handle that is going away.
      setConnected(false);
      setLiveDepths(null);
      try {
        const r = await apiCall("set_poll", p);
        if (r && r.ok) {
          setPolling(p);
          if (!r.restarted || r.reconnected) setConnected(true);else pushNotice("The keyboard restarted but has not come back yet. Aether reconnects when it does.", {
            label: "Restarting"
          });
        } else {
          if (r && !r.unsupported) pushNotice(`Polling rate not changed: ${r && r.error || "no reply"}`);
          const s = await apiCall("status");
          setConnected(!!(s && s.connected));
        }
      } finally {
        restartingRef.current = false;
        setPollRestarting(false);
      }
    };

    // The screen follows the reply: a refused start never shows "calibrating",
    // and a refused stop keeps the Stop button so it can be pressed again.
    const calibPending = useRef(false);
    const handleCalibrate = start => {
      if (calibPending.current) return;
      calibPending.current = true;
      bridgeReply("calibrate", start, false).then(r => {
        // lighting keeps running during calibration
        calibPending.current = false;
        if (r && r.ok) {
          if (start) setCalibratedKeys(new Set());
          setCalibrating(start);
        } else if (!r.unsupported) {
          pushNotice(start ? `Calibration did not start: ${r.error || "no reply"}` : `Calibration did not stop: ${r.error || "no reply"}`);
        }
      });
    };
    // A disconnect disarms calibration on the board side.
    useEffect(() => {
      if (!connected) setCalibrating(false);
    }, [connected]);

    // Gamepad: push the current map then toggle capture on/off.
    const [gamepadError, setGamepadError] = useState(null); // {msg, needsDriver}
    const handleGamepadToggle = on => {
      if (on) setGamepadError(null);
      // pywebview runs every bridge call on its own thread, so two back-to-back
      // calls are NOT ordered. Push the map first and only then enable capture,
      // or the pad could open with the previous map and immediately reopen.
      // The toggle only shows the new state once the backend confirmed it.
      const prep = on ? apiCall("set_gamepad_map", gamepadMap) : Promise.resolve({
        ok: true
      });
      prep.then(m => m && m.ok === false ? m : apiCall("set_gamepad_capture", on)).then(r => {
        if (!(r && r.ok)) {
          if (on) setGamepadOn(false);
          setGamepadError({
            msg: r && r.error || "failed",
            needsDriver: !!(r && r.needs_vigembus)
          });
        } else {
          setGamepadOn(on);
          setGamepadError(null);
          if (on) padMapOk.current = gamepadMap; // the map capture runs with
        }
      });
    };
    const handleInstallVigem = async () => {
      setGamepadError({
        msg: "installing ViGEmBus (approve the UAC prompt)…",
        needsDriver: false,
        installing: true
      });
      const r = await apiCall("install_vigembus");
      if (r && r.ok) setGamepadError({
        msg: "ViGEmBus installed — try capture again.",
        needsDriver: false
      });else setGamepadError({
        msg: r && r.error || "install failed",
        needsDriver: true
      });
    };
    // Capture off: the map is only local state (pushed when capture turns on).
    // Capture on: it goes live. The editor follows the input immediately (its
    // threshold slider fires per drag step, and every live apply reopens the
    // virtual pad, so waiting for each round trip would make it unusable), but
    // a map the backend REFUSES never sticks: the editor snaps back to the last
    // map the backend accepted and the error is shown. Only the newest request
    // decides (a drag sends many).
    const padMapOk = useRef(null); // last map the backend accepted
    const padMapSeq = useRef(0);
    const handleGamepadMapApply = async map => {
      if (padMapOk.current === null) padMapOk.current = gamepadMap;
      setGamepadMap(map);
      if (!gamepadOn) {
        padMapOk.current = map;
        return {
          ok: true
        };
      }
      const seq = ++padMapSeq.current;
      const r = await apiCall("set_gamepad_map", map);
      if (seq !== padMapSeq.current) return r;
      if (r && r.ok) {
        padMapOk.current = map;
        setGamepadError(null);
      } else {
        setGamepadMap(padMapOk.current);
        setGamepadError({
          msg: r && r.error || "gamepad map not applied",
          needsDriver: !!(r && r.needs_vigembus)
        });
        // set_gamepad_map reopens the pad; a failed reopen leaves capture off.
        const s = await apiCall("gamepad_status");
        if (s && s.ok && !s.capturing) setGamepadOn(false);
      }
      return r;
    };
    const handlePickSwitch = id => {
      // Pass the registry switch id itself: Api.set_switch_codes resolves it
      // against THE ACTIVE BOARD's `actuation.switches` table and fails closed on
      // an unknown id. (A hardcoded id→code table here would silently send the
      // Win60's bytes to every other board.)
      // A board that declares no table (or no board data at all — registry
      // unreadable) can only take a raw code, so keep the legacy Win60 bytes
      // for exactly that case.
      const table = board && board.actuation && board.actuation.switches;
      const legacy = {
        hm1: 1,
        hh1: 2,
        cy1: 3,
        tc1: 5
      };
      const arg = Array.isArray(table) && table.length ? String(id) : legacy[id] || 1;
      if (!connected) {
        setSwitchId(id);
        return Promise.resolve({
          ok: true,
          offline: true
        });
      }
      // Only show the new switch once the board took it.
      return apiCall("set_switch_codes", Array.from(selectedKeys), arg).then(r => {
        if (r && r.ok) setSwitchId(id);else if (!(r && r.unsupported)) pushNotice(`Switch profile not written: ${r && r.error || "no reply"}`);
        return r;
      });
    };

    // Effect zones (Custom mode): a group of keys running their own effect.
    const addZone = () => {
      const codes = Array.from(selectedKeys);
      if (!codes.length) return;
      setZones(zs => [...zs, {
        id: Date.now(),
        codes,
        mode: "twinkle",
        colors: ["#ff1f5a", "#00f5ff"],
        speed: 60
      }]);
    };
    const updateZone = (id, patch) => setZones(zs => zs.map(z => z.id === id ? {
      ...z,
      ...patch
    } : z));
    const removeZone = id => setZones(zs => zs.filter(z => z.id !== id));
    const handleSocdApply = profiles => {
      const pairs = socdPairsFrom(profiles);
      // No complete pair = clear: the keyboard keeps its pairs in flash, so
      // skipping the call (as before) left the old pairs active on the board.
      return apiCall("set_socd", pairs).then(r => {
        if (!(r && r.ok) && !(r && r.unsupported)) pushNotice(`SOCD not written: ${r && r.error || "no reply"}`);
        return r;
      });
    };

    // ---- game auto-switch (games.py) ------------------------------------------
    // Python detects games and decides, debounced 5 s, which profile should be
    // active; games_status().switch carries that decision with a sequence
    // number. We poll it (WebView2 timers keep full rate while hidden: see
    // app_web.main), switch the profile exactly like the profile menu (the
    // lighting effects below then re-send), and hand the profile's actuation /
    // RT / SOCD to apply_profile_to_board, which skips anything the board
    // already holds and defers the write while the board is offline.
    // games_sync reports the active profile and the newest switch handled, so
    // Python can tell a manual switch (no revert) from its own.
    const gameSeqRef = useRef(0);
    const activeIdRef = useRef(activeId);
    activeIdRef.current = activeId;
    const profilesRef = useRef(profiles);
    profilesRef.current = profiles;
    const switchProfileRef = useRef(null);
    switchProfileRef.current = switchProfile;
    const [actReadNonce, setActReadNonce] = useState(0); // bump = re-read actuation
    // The latest games_status() for the Dashboard (same 2 s poll, no second
    // loop). Only the fields it shows; deduped so an unchanged poll costs no render.
    const [gamesInfo, setGamesInfo] = useState(null);
    const profileListKey = JSON.stringify(profiles.map(p => [p.id, p.name || ""]));
    const gameSync = (active, seq) => apiCall("games_sync", {
      activeProfile: active,
      handledSeq: seq,
      profiles: profilesRef.current.map(p => ({
        id: p.id,
        name: p.name || ""
      }))
    });
    useEffect(() => {
      if (hydrated) gameSync(activeId, gameSeqRef.current);
    }, [hydrated, activeId, profileListKey]);
    useEffect(() => {
      if (!hydrated) return;
      let alive = true,
        busy = false;
      const applyGameSwitch = async sw => {
        const p = profilesRef.current.find(x => x.id === sw.profileId);
        if (p && p.id !== activeIdRef.current && switchProfileRef.current) switchProfileRef.current(p.id);
        await gameSync(p ? p.id : activeIdRef.current, sw.seq);
        if (!p) return;
        const r = await apiCall("apply_profile_to_board", profileBoardSpec(p.state));
        if (r && r.ok && r.actuation === "written") setActReadNonce(n => n + 1);else if (r && r.ok === false && !r.unsupported) pushNotice(`Game profile not applied to the keyboard: ${r.error || "no reply"}`);
      };
      const tick = async () => {
        if (!alive || busy) return;
        busy = true;
        try {
          const s = await apiCall("games_status");
          if (alive && s && s.ok) {
            const view = {
              available: !!s.available,
              autoSwitch: !!s.autoSwitch,
              active: s.active || null,
              foreground: s.foreground || null,
              detected: Array.isArray(s.detected) ? s.detected : []
            };
            setGamesInfo(prev => sameJson(prev, view) ? prev : view);
          }
          const sw = s && s.ok ? s.switch : null;
          if (alive && sw && sw.seq > gameSeqRef.current) {
            gameSeqRef.current = sw.seq;
            await applyGameSwitch(sw);
          }
        } catch {}
        busy = false;
      };
      tick();
      const id = setInterval(tick, 2000);
      return () => {
        alive = false;
        clearInterval(id);
      };
    }, [hydrated]);

    /* ===== HID bridge: effects (push state to the board) ===== */
    // Persist the auto-connect preference.
    useEffect(() => {
      try {
        localStorage.setItem("aether-autoconnect", autoConnect ? "1" : "0");
      } catch {}
    }, [autoConnect]);

    // ---- tray "mini mode" bridge --------------------------------------------
    // The tray panel (tray.py) never touches the board itself: it sets
    // `pattern`/`speed` HERE through window.__aetherTraySet, so the same
    // per-board dispatch + settings persistence run as for a click in the
    // Lighting tab — and it reads state back from Api.tray_sync, which we push
    // whenever anything it shows changes (the effect list is the exact grid the
    // Lighting tab offers for the active board).
    useEffect(() => {
      window.__aetherTraySet = patch => {
        if (!patch) return;
        if (typeof patch.pattern === "string") setPattern(patch.pattern);
        if (patch.speed != null && Number.isFinite(Number(patch.speed))) setSpeed(Math.max(0, Math.min(100, Math.round(Number(patch.speed)))));
      };
      return () => {
        delete window.__aetherTraySet;
      };
    }, []);
    useEffect(() => {
      const bl = board && board.lighting || null;
      const LB = window.AetherWorkspaces && window.AetherWorkspaces.LIGHTING_BOARD;
      const grid = LB && LB.modeGridFor ? LB.modeGridFor(bl) : [];
      apiCall("tray_sync", {
        pattern,
        speed,
        connected: !!connected,
        board: board && board.name || null,
        effects: grid.map(m => ({
          id: m.id,
          label: m.label,
          icon: m.icon || ""
        }))
      });
      // `board` by slug, not identity: the 5 s roster poll rebuilds the object.
    }, [pattern, speed, connected, board && board.slug]);

    // One-shot auto-connect on launch, only if the user opted in. Fires once,
    // after hydration resolves `autoConnect` from settings.json, so a persisted
    // preference is honored. Guarded by a ref so it never fires twice.
    const didAuto = useRef(false);
    useEffect(() => {
      if (!hydrated || didAuto.current) return;
      didAuto.current = true;
      if (autoConnect && !connected) togglePair();
    }, [hydrated]);

    // Auto-reconnect watchdog: while Auto is on, poll the real device state and
    // (re)connect whenever the board appears — covers unplug/replug, not just
    // launch. Uses refs so the long-lived interval never reads stale state.
    //
    // status() PROVES the link (Api._probe_link: a recent reply or a heartbeat
    // probe), so a board that re-enumerated under a stale handle (Poll Rate
    // change, replug) now reads as disconnected and is reconnected here. The
    // false -> true flip of `connected` is what re-sends the current lighting
    // effect (both lighting effects below depend on `connected`) and re-opens
    // Travel Test; the backend restores the live reader and gamepad capture.
    // With Auto off the watchdog still reports a lost link (Linked -> Offline)
    // while connected, but never reconnects on its own.
    const connectedRef = useRef(connected);
    connectedRef.current = connected;
    const connectingRef = useRef(connecting);
    connectingRef.current = connecting;
    useEffect(() => {
      if (!hydrated) return;
      let alive = true,
        busy = false;
      const tick = async () => {
        if (!alive || busy || connectingRef.current || restartingRef.current) return;
        if (!autoConnect && !connectedRef.current) return; // nothing to watch
        if (userDisconnected.current && !connectedRef.current) return; // held offline
        busy = true;
        try {
          const s = await apiCall("status");
          const isOpen = !!(s && s.connected);
          if (s && s.restarting) {
            busy = false;
            return;
          } // set_poll owns the link
          if (isOpen) {
            if (!connectedRef.current && !userDisconnected.current) setConnected(true);
          } else {
            if (connectedRef.current) {
              setConnected(false);
              setLiveDepths(null);
            }
            if (autoConnect && !userDisconnected.current) {
              const r = await apiCall("connect");
              if (alive && r && r.ok) setConnected(true);
            }
          }
        } catch {}
        busy = false;
      };
      const id = setInterval(tick, 2500);
      return () => {
        alive = false;
        clearInterval(id);
      };
    }, [hydrated, autoConnect]);

    // Lighting. ALL animated effects run on the HOST per-key engine so their
    // behaviour is consistent and matches the names (auto Ripple/Cross/Fireworks,
    // distinct Striation, directional flow, etc.) regardless of color count.
    // Only Static and Full-RGB use the firmware mode. `section` is intentionally
    // NOT a dependency: switching tabs never re-sends.
    //
    // PER-BOARD DISPATCH: the firmware-vs-host decision and every byte of the
    // resulting call are built by buildLightCalls (workspaces/lighting.jsx, one
    // source of truth shared with the verification harness) from THE ACTIVE
    // BOARD's registry mode table — never from the hardcoded Win60 MODE_BYTE
    // table, whose `?? 0` fallback meant LIGHTS OFF on the MINI 60 HE PRO.
    // When there is no board mode table at all (no bridge / board fetch failed)
    // buildLightCalls returns null and the legacy branch below runs — exactly
    // today's shipped code path, byte for byte.
    //
    // `board` is read through a ref and keyed by slug so the 5s roster poll
    // (which rebuilds the object identity) never re-sends lighting; a genuine
    // board switch (slug change) re-resolves and re-sends once.
    // A failed lighting write is shown once per notice lifetime, however many
    // writes a slider drag produces.
    const lightFailAt = useRef(0);
    const lightReply = r => {
      if (r.ok !== false || r.unsupported) return; // unsupported has its own notice
      const now = Date.now();
      if (now - lightFailAt.current < 6000) return;
      lightFailAt.current = now;
      pushNotice(`Lighting not written: ${r.error || "no reply"}`);
    };
    // In order, like callSeq, checking every reply.
    const sendLight = calls => calls.reduce((p, c) => p.then(() => bridgeReply(...c).then(lightReply)), Promise.resolve());
    const boardRef = useRef(null);
    boardRef.current = board;
    const boardSlug = board && board.slug || null;
    const lightTimer = useRef(null);
    useEffect(() => {
      if (!connected) return;
      if (pattern === "custom") return; // custom effect (below) owns the engine
      clearTimeout(lightTimer.current);
      lightTimer.current = setTimeout(() => {
        // Unified brightness: do NOT pre-scale the bg by bgBright here. The host
        // engine applies the main `brightness` to both fg and bg equally, so any
        // pre-scaling here would make the bg dimmer than the effect colors by
        // exactly the bgBright ratio (the two used to fight).
        const bgScaled = hexToRgbArr(bgColor);
        const bl = boardRef.current && boardRef.current.lighting || null;
        const LB = window.AetherWorkspaces && window.AetherWorkspaces.LIGHTING_BOARD;
        const built = LB && LB.buildLightCalls ? LB.buildLightCalls(bl, {
          pattern,
          power,
          fullColor,
          colors,
          bgColor,
          brightness,
          speed,
          direction,
          striOrient
        }) : null;
        if (built) {
          // Sequential, not forEach: pywebview dispatches each bridge call on
          // its own thread, so ["stop_multicolor", "set_light"] fired together
          // can land as set_light THEN stop — the engine's last frame overwrites
          // the static colour and the board is left on stale Custom pixels.
          sendLight(built.calls);
          // Honest fallback: the selected mode exists on neither this board's
          // firmware nor the host engine — static was shown instead of silently
          // sending a byte that may mean OFF. Same notice pipe as the backend's
          // {unsupported:true} results.
          if (built.notice) {
            const msg = built.notice;
            const id = Date.now() + Math.random();
            setBoardNotices(ns => ns.some(n => n.msg === msg) ? ns : [...ns.slice(-3), {
              id,
              feature: "lighting",
              msg
            }]);
            setTimeout(() => setBoardNotices(ns => ns.filter(n => n.id !== id)), 6000);
          }
          return;
        }
        // Legacy path (no board mode table): today's shipped Win60-era code.
        // Animated effects run on the HOST per-key engine so they can show the
        // full multi-color palette (firmware effects only hold one fg+bg). Only
        // Static and Full-RGB use the firmware mode directly.
        const useHost = power && !fullColor && pattern !== "static";
        if (useHost) {
          sendLight([["start_multicolor", pattern, colors.map(hexToRgbArr), bgScaled, brightness, speed, direction, striOrient]]);
        } else {
          const [r, g, b] = hexToRgbArr(colors[0] || "#ffffff");
          const [br, bg, bb] = bgScaled;
          sendLight([["stop_multicolor"], ["set_light", MODE_BYTE[pattern] ?? 0, r, g, b, briByte(brightness), spdByte(speed), br, bg, bb, direction, power, fullColor ? 1 : 0]]);
        }
      }, 70);
      return () => clearTimeout(lightTimer.current);
    }, [connected, pattern, colors, bgColor, brightness, speed, power, fullColor, direction, bgBright, striOrient, lightNonce, calibrating, boardSlug]);

    // Custom mode: effect zones if any are defined (each key group runs its own
    // animated effect), otherwise static per-key colors.
    useEffect(() => {
      if (!connected || pattern !== "custom") return;
      if (zones.length) {
        // Unified brightness: do NOT pre-scale the bg by bgBright here. The host
        // engine applies the main `brightness` to both fg and bg equally, so any
        // pre-scaling here would make the bg dimmer than the effect colors by
        // exactly the bgBright ratio (the two used to fight).
        const bgScaled = hexToRgbArr(bgColor);
        sendLight([["start_zones", zones.map(z => ({
          codes: z.codes,
          mode: z.mode,
          colors: (z.colors || []).map(hexToRgbArr),
          bg: bgScaled,
          // keys outside zones + zone backdrops use it
          brightness,
          speed: z.speed != null ? z.speed : speed,
          direction
        }))]]);
      } else {
        const map = {};
        Object.entries(perKeyColors || {}).forEach(([code, hex]) => {
          map[code] = hexToRgbArr(hex);
        });
        // Brightness/speed steps on THIS board's scale (Win60: 4 == the default,
        // so its bytes are unchanged; MINI 60 HE PRO: 5).
        const bl = boardRef.current && boardRef.current.lighting || null;
        // Ordered: the engine must be stopped BEFORE the per-key table lands.
        // With nothing painted the backend answers "no colors": not a failure.
        (Object.keys(map).length ? sendLight : callSeq)([["stop_multicolor"], ["set_custom_colors", map, briByte(brightness, bl && bl.brightnessMax || 4), spdByte(speed, bl && bl.speedMax || 4)]]);
      }
    }, [connected, pattern, perKeyColors, brightness, speed, zones, direction, bgColor, bgBright, lightNonce, calibrating, boardSlug]);

    // Actuation / Rapid Trigger: EXPLICIT apply only.
    //
    // Earlier versions streamed slider changes to the device on every selection
    // or value change. That stream-on-change model had a fatal UX failure: the
    // global `selectedKeys` set leaks across tabs (Lighting "Select All" stays
    // selected when you enter Actuation), so the very first slider movement
    // would silently push the new travel to every key. Worse, debouncing only
    // hides the symptom — by the time the user notices the slider has moved
    // off where they want, the firmware has already committed the write to a
    // selection they didn't realise was active.
    //
    // The driver-style fix is the one the user expected all along: select keys,
    // pick values, click Apply. The slider value is local React state until
    // they hit Apply, at which point we write to EXACTLY the selection shown in
    // the badge ("N selected"). Nothing else can race the write.
    // Read every key's stored actuation back from the firmware, normalise it to
    // {code: mm}, and stash it on JS state so the board can render per-key.
    // A key whose stored value is unknown shows "—", not what it held before.
    const forgetPerKey = codes => {
      const drop = prev => {
        const next = {
          ...prev
        };
        codes.forEach(c => delete next[c]);
        return next;
      };
      setPerKeyActuation(drop);
      setPerKeyTrigger(drop);
    };
    const refreshPerKeyActuation = async () => {
      if (!connected) return;
      const r = await apiCall("verify_actuation", []);
      if (r && r.no_reply) {
        setPerKeyActuation({});
        setPerKeyTrigger({});
        pushNotice("The keyboard did not answer, so its stored actuation is unknown", {
          label: "Check"
        });
        return;
      }
      if (!r || r.ok === false || !r.actuation_mm) return;
      setPerKeyActuation(r.actuation_mm);
      if (r.trigger) setPerKeyTrigger(r.trigger);
    };
    // On connect, snapshot per-key actuation once so the board reflects reality
    // before the user touches anything.
    // A game profile that rewrote actuation re-reads it too (actReadNonce).
    useEffect(() => {
      if (connected) refreshPerKeyActuation();
    }, [connected, actReadNonce]);

    // Returns the backend result so the widget only confirms a real write.
    // The board view is then drawn from the FIRMWARE's read-back of the keys
    // (the whole-board sweep is ~0.12 s on the WIN 60 HE), never from the
    // values we asked for: an "ok" from a write that went nowhere used to
    // paint numbers the keyboard never stored.
    //
    // writeActuation is that one path (write, then firmware read-back) for
    // every caller: the Actuation Apply button and Analytics' "Apply
    // suggestion" (roadmap Phase 4), which passes the key's own trigger mode
    // and RT pair so a rapid-trigger key stays rapid-trigger.
    const writeActuation = async (codes, travel, mode, rtP, rtR) => {
      if (!connected) return {
        ok: false,
        error: "not connected"
      };
      if (!codes || codes.length === 0) return {
        ok: false,
        error: "no keys selected"
      };
      const r = await apiCall("set_trigger_codes", codes, travel, mode ? rtP : 0, mode ? rtR : 0, mode);
      if (!(r && r.ok)) {
        if (!(r && r.unsupported)) pushNotice(`Actuation not written: ${r && r.error || "no reply"}`);
        return r || {
          ok: false,
          error: "no reply"
        };
      }
      const v = await apiCall("verify_actuation", codes);
      if (v && v.ok && v.actuation_mm) {
        setPerKeyActuation(prev => ({
          ...prev,
          ...v.actuation_mm
        }));
        if (v.trigger) setPerKeyTrigger(prev => ({
          ...prev,
          ...v.trigger
        }));
        const missing = codes.filter(c => v.actuation_mm[c] == null);
        const off = codes.filter(c => v.actuation_mm[c] != null && Math.abs(v.actuation_mm[c] - travel) > 0.006);
        if (off.length) pushNotice(`Read-back differs from what was written on ${off.length} key(s)` + ` (e.g. ${off[0]}: ${v.actuation_mm[off[0]].toFixed(2)} mm)`, {
          label: "Check"
        });
        if (missing.length) {
          forgetPerKey(missing);
          pushNotice(`The keyboard did not answer for ${missing.length} key(s), so their stored actuation is unknown`, {
            label: "Check"
          });
        }
        return {
          ...r,
          readback: v.actuation_mm,
          confirmed: !missing.length && !off.length
        };
      }
      forgetPerKey(codes);
      pushNotice(v && v.no_reply ? "Actuation sent, but the keyboard did not answer the read-back, so it may not have been applied" : "Actuation sent, but the read-back failed, so the stored actuation is unknown", {
        label: "Check"
      });
      return {
        ...r,
        readback: null,
        confirmed: false
      };
    };
    const applyActuation = () => writeActuation(Array.from(selectedKeys), actuation, rtEnabled ? 13 : 0, rtPress, rtRelease);
    // Analytics auto-tune: an explicit click only, never automatic.
    const applyTuneSuggestion = s => {
      if (!s || !Array.isArray(s.codes) || typeof s.suggested_mm !== "number") return Promise.resolve({
        ok: false,
        error: "no suggestion"
      });
      return writeActuation(s.codes, s.suggested_mm, s.mode || 0, s.rt_press_mm || 0, s.rt_release_mm || 0);
    };
    const applyDeadband = async () => {
      if (!connected) return {
        ok: false,
        error: "not connected"
      };
      const codes = Array.from(selectedKeys);
      const globalScope = !!(board && board.actuation && board.actuation.deadzoneScope === "global");
      if (codes.length === 0 && !globalScope) return {
        ok: false,
        error: "no keys selected"
      };
      const r = await apiCall("set_deadband_codes", codes, deadTop, deadBottom);
      if (!(r && r.ok) && !(r && r.unsupported)) pushNotice(`Dead band not written: ${r && r.error || "no reply"}`);
      return r || {
        ok: false,
        error: "no reply"
      };
    };

    // Travel Test: stream live analog depth for ALL keys (so any keypress shows,
    // not just the selected ones) and mirror it onto the on-screen board.
    // The Dashboard's "Live depth" hero holds the same stream through liveView
    // (one loop, one "analog" reader owner); it drops the hold when it leaves
    // that mode or unmounts, and the reader closes once nobody wants it.
    const [liveView, setLiveView] = useState(false);
    const liveWanted = travelTest || liveView;
    // The Actuation tab shows live depth from the start; its switch turns it off until the tab is opened again.
    useEffect(() => {
      setTravelTest(section === "actuation");
    }, [section]);
    useEffect(() => {
      if (!connected || !liveWanted) {
        if (connected) apiCall("close_analog");
        setLiveDepths(null);
        return;
      }
      let alive = true,
        inflight = false;
      // [] = all keys. A board that cannot stream its depth must not show the switch as on.
      apiCall("open_analog_codes", []).then(r => {
        if (alive && r && r.ok === false) setTravelTest(false);
      });
      const id = setInterval(() => {
        // Hidden window: nobody can see the board, so don't serialise ~60 key
        // depths over the bridge 30x/s. `inflight` stops ticks queueing up
        // behind a slow bridge round-trip (WebView2 can stall for tens of ms).
        if (document.hidden || inflight) return;
        inflight = true;
        apiCall("read_live").then(d => {
          inflight = false;
          if (alive && d && typeof d === "object" && !(d.ok === false)) {
            setLiveDepths(prev => JSON.stringify(prev) === JSON.stringify(d) ? prev : d);
          }
        }).catch(() => {
          inflight = false;
        });
      }, 33); // ~30fps — smooth enough for visual depth, doesn't starve the lighting stream
      return () => {
        alive = false;
        clearInterval(id);
      };
    }, [connected, liveWanted]);

    // Calibration: the firmware reports each key the moment it's calibrated. Poll
    // those codes and mark them — they light up green both on screen and (driven by
    // Python) on the physical board. Lighting is killed on the Python side at start.
    useEffect(() => {
      if (!connected || !calibrating) return;
      let alive = true;
      let lastCount = 0,
        lastChange = Date.now();
      const finish = () => {
        if (!alive) return;
        alive = false;
        clearInterval(id);
        handleCalibrate(false);
      };
      const id = setInterval(() => {
        apiCall("read_calibrated").then(r => {
          if (!alive || !r || r.ok === false || !Array.isArray(r.codes)) return;
          setCalibratedKeys(prev => {
            if (r.codes.length === prev.size && r.codes.every(c => prev.has(c))) return prev;
            return new Set(r.codes);
          });
          if (r.codes.length !== lastCount) {
            lastCount = r.codes.length;
            lastChange = Date.now();
          }
          // Auto-finish: firmware "done" signal, OR no new key calibrated for 3s
          // after at least one was (so you're never stuck waiting on the button).
          if (r.aborted) {
            pushNotice(`Calibration stopped: ${r.aborted}. Start it again.`);
            return finish();
          }
          if (r.done) return finish();
          if (lastCount > 0 && Date.now() - lastChange > 3000) return finish();
        });
      }, 80);
      return () => {
        alive = false;
        clearInterval(id);
      };
    }, [connected, calibrating]);

    // Mirror the live host effect onto the IN-APP keyboard: poll the current frame
    // while on the Lighting tab and paint each key with its real animated color.
    // The engine produces frames at effects.FPS (60) — the previous 50ms (~20fps)
    // poll showed only every third frame, which read as choppy. Poll at the
    // engine's rate (~16ms) so the on-screen keyboard is as smooth as the effect
    // actually runs. This does NOT starve the board stream the old comment warned
    // about: get_light_frame just returns the engine's last_frame (a cheap dict
    // read, microseconds of GIL), and the engine spends its time in cmd-9 HID
    // writes — I/O that releases the GIL — so the extra polls have room. The
    // dedupe below skips a re-render whenever the frame hasn't changed, so a
    // board capped below 60fps (its engine produces frames slower) costs nothing.
    //
    // A board that declares `lighting.hostEngineMaxFps` (MINI 60 HE PRO: 28)
    // produces frames no faster than that, so polling it at 60 Hz would just
    // fetch the same frame twice; poll at the engine's actual rate instead.
    const mirrorFps = Math.max(1, Math.min(60, board && board.lighting && +board.lighting.hostEngineMaxFps || 60));
    const MIRROR_MS = Math.round(1000 / mirrorFps); // keep in step with effects.FPS
    useEffect(() => {
      if (!connected || section !== "lighting") {
        setLightFrame(null);
        return;
      }
      let alive = true,
        inflight = false;
      const id = setInterval(() => {
        if (inflight) return; // don't queue behind a slow bridge call
        if (document.hidden) return; // nothing to mirror to while minimised
        inflight = true;
        apiCall("get_light_frame").then(f => {
          inflight = false;
          if (!alive) return;
          const valid = f && typeof f === "object" && !(f.ok === false) && Object.keys(f).length ? f : null;
          setLightFrame(prev => JSON.stringify(prev) === JSON.stringify(valid) ? prev : valid);
        }).catch(() => {
          inflight = false;
        });
      }, MIRROR_MS);
      return () => {
        alive = false;
        clearInterval(id);
      };
    }, [connected, section, MIRROR_MS]);

    // Deepest currently-pressed key, for the switch-cutaway animation.
    const liveMax = useMemo(() => {
      if (!liveDepths) return 0;
      let m = 0;
      for (const k in liveDepths) {
        const v = +liveDepths[k] || 0;
        if (v > m) m = v;
      }
      return m;
    }, [liveDepths]);

    // Live effect colors for the in-app keyboard (overrides the static preview).
    const ledMapLive = useMemo(() => {
      if (!lightFrame || !power) return null;
      const m = {};
      for (const code in lightFrame) m[code] = rgbToHex(lightFrame[code]);
      return m;
    }, [lightFrame, power]);

    // Hero badge & breadcrumb vary by section
    const breadcrumb = useMemo(() => {
      const profName = (profiles.find(p => p.id === activeId) || {}).name || "Profile";
      const secName = NAV.find(n => n.id === section)?.label || "";
      return `${profName} · ${secName}`;
    }, [profiles, activeId, section]);
    const heroBadge = section === "actuation" ? /*#__PURE__*/React.createElement("div", {
      className: "flex items-center gap-2"
    }, /*#__PURE__*/React.createElement(Stat, {
      label: "Actuation",
      value: `${actuation.toFixed(2)}mm`
    }), /*#__PURE__*/React.createElement(Stat, {
      label: "Polling",
      value: `${polling}KHz`
    }), /*#__PURE__*/React.createElement(Stat, {
      label: "Selected",
      value: `${selectedKeys.size}`
    })) : section === "lighting" ? /*#__PURE__*/React.createElement("div", {
      className: "flex items-center gap-2"
    }, /*#__PURE__*/React.createElement(Stat, {
      label: "Mode",
      value: pattern
    }), /*#__PURE__*/React.createElement(Stat, {
      label: "Brightness",
      value: `${Math.round(brightness)}%`
    }), /*#__PURE__*/React.createElement(Stat, {
      label: "Colors",
      value: `${colors.length}`
    })) : section === "socd" ? /*#__PURE__*/React.createElement("div", {
      className: "flex items-center gap-2"
    }, /*#__PURE__*/React.createElement(Stat, {
      label: "Pairs",
      value: `${socdProfiles.filter(p => p.k1 && p.k2).length}`
    })) : section === "keymap" ? /*#__PURE__*/React.createElement("div", {
      className: "flex items-center gap-2 p-1 rounded-xl border border-[var(--line)] bg-white/[0.02]"
    }, ["default", "fn"].map(l => /*#__PURE__*/React.createElement("button", {
      key: l,
      onClick: () => setLayer(l),
      className: `px-3 h-7 rounded-lg font-display text-[11px] uppercase tracking-[0.16em] transition-all
                      ${layer === l ? "bg-[var(--accent)] text-[var(--accent-fg)] shadow-[0_0_14px_var(--accent-glow)]" : "text-[var(--text-dim)] hover:text-[var(--text)]"}`
    }, l === "default" ? "Default Layer" : "Fn Layer"))) : null;
    const leftSlot = section === "actuation" ? /*#__PURE__*/React.createElement(ActuationToolbar, {
      onSelectAll: () => {
        const all = new Set(window.AetherKeyboard.KB_ROWS.flat().map(([_, __, c]) => c));
        setSelectedKeys(all);
      },
      onSelectInvert: () => {
        const all = window.AetherKeyboard.KB_ROWS.flat().map(([_, __, c]) => c);
        setSelectedKeys(prev => new Set(all.filter(c => !prev.has(c))));
      },
      onDeselectAll: () => setSelectedKeys(new Set()),
      onResetTrigger: () => {
        setActuation(1.70);
        setRtPress(0.05);
        setRtRelease(0.05);
      }
    }) : null;

    // Selection helpers (were the ActuationToolbar / lighting select-all actions).
    const selectAllKeys = () => {
      const all = new Set(window.AetherKeyboard.KB_ROWS.flat().map(([_, __, c]) => c));
      setSelectedKeys(all);
    };
    const selectInvertKeys = () => {
      const all = window.AetherKeyboard.KB_ROWS.flat().map(([_, __, c]) => c);
      setSelectedKeys(prev => new Set(all.filter(c => !prev.has(c))));
    };
    const deselectAllKeys = () => setSelectedKeys(new Set());
    const resetTrigger = () => {
      setActuation(1.70);
      setRtPress(0.05);
      setRtRelease(0.05);
    };
    // Both resolve to the backend's reply, so the editor only claims what happened.
    const refused = error => Promise.resolve({
      ok: false,
      error
    });
    const remapSelected = label => {
      const hid = HID_BY_LABEL[label];
      if (!selectedKeys.size) return refused("no keys selected");
      if (hid == null) return refused(`${label} cannot be assigned`);
      if (!connected) return refused("the keyboard is not connected");
      return bridgeReply("set_remap", Array.from(selectedKeys), hid);
    };
    const resetRemapSelected = () => {
      if (!selectedKeys.size) return refused("no keys selected");
      if (!connected) return refused("the keyboard is not connected");
      return bridgeReply("reset_remap", Array.from(selectedKeys));
    };

    /* ============================================================
       ctx — the single object every workspace widget reads from. Carries ALL
       existing state + handlers (no new backend). Section files (ACTUATION_WIDGETS
       etc.) call only ctx.* — this is the LOCKED contract for parallel waves.
       ============================================================ */
    const ctx = {
      // bridge + connection
      apiCall,
      connected,
      connecting,
      togglePair,
      autoConnect,
      setAutoConnect,
      // profiles / persistence
      profiles,
      activeId,
      switchProfile,
      renameProfile,
      addProfile,
      duplicateProfile,
      deleteProfile,
      applyState,
      collectState,
      activeProfileName: (profiles.find(p => p.id === activeId) || {}).name || "Profile",
      // theme
      theme,
      setTheme,
      themeOpen,
      setThemeOpen,
      setWizardOpen,
      setSubmitOpen,
      // section
      section,
      setSection,
      // key selection (shared across workspaces)
      selectedKeys,
      setSelectedKeys,
      selectedKey,
      selectAllKeys,
      selectInvertKeys,
      deselectAllKeys,
      // actuation / rapid trigger
      actuation,
      setActuation,
      rtPress,
      setRtPress,
      rtRelease,
      setRtRelease,
      rtEnabled,
      setRtEnabled,
      resetTrigger,
      applyActuation,
      applyDeadband,
      refreshPerKeyActuation,
      perKeyActuation,
      perKeyTrigger,
      writeActuation,
      applyTuneSuggestion,
      deadTop,
      setDeadTop,
      deadBottom,
      setDeadBottom,
      switchId,
      handlePickSwitch,
      polling,
      handleSetPolling,
      pollRestarting,
      // travel test + calibration telemetry
      travelTest,
      setTravelTest,
      liveDepths,
      liveMax,
      liveView,
      setLiveView,
      calibrating,
      handleCalibrate,
      calibratedKeys,
      // keymap
      layer,
      setLayer,
      HID_BY_LABEL,
      remapSelected,
      resetRemapSelected,
      // lighting
      colors,
      setColors,
      bgColor,
      setBgColor,
      perKeyColors,
      setPerKeyColors,
      pattern,
      setPattern,
      brightness,
      setBrightness,
      speed,
      setSpeed,
      power,
      setPower,
      fullColor,
      setFullColor,
      direction,
      setDirection,
      striOrient,
      setStriOrient,
      bgBright,
      setBgBright,
      zones,
      addZone,
      updateZone,
      removeZone,
      ledMap,
      ledMapLive,
      // socd
      handleSocdApply,
      socdProfiles,
      setSocdProfiles,
      socdActive,
      setSocdActive,
      // gamepad
      gamepadOn,
      handleGamepadToggle,
      gamepadMap,
      handleGamepadMapApply,
      DEFAULT_PAD_MAP,
      gamepadError,
      handleInstallVigem,
      // games (Dashboard tile): latest games_status() view, null until polled
      games: gamesInfo,
      // board awareness — same object as the React BoardContext value; workspaces
      // may read either ctx.board or window.AetherBoard.useBoard(). Contract in
      // components/board-context.jsx. null only if board-context.jsx failed to load.
      board: boardCtx
    };

    // The whole existing tree, unchanged — board-awareness overlays are appended
    // after <main> and the tree is (optionally) wrapped in the BoardContext
    // provider below.
    // Capability-gated tabs: filter the section list per board, and if the
    // open section just became unavailable (board switch / first board data)
    // fall back to the (ungated) Dashboard rather than an orphaned workspace.
    // The Gamepad tab is also hidden where the PLATFORM cannot provide a pad
    // (macOS). padSupported null = not yet known: keep the tab, so the nav does
    // not reflow on the platforms that do support it. A saved section:"gamepad"
    // from another machine falls back the same way as a capability-gated tab.
    const padHidden = id => id === "gamepad" && padSupported === false;
    const sectionDefs = useMemo(() => SECTION_DEFS.filter(sdef => sectionAllowed(sdef.id, board) && !padHidden(sdef.id)), [board, padSupported, bridgeTick]);
    useEffect(() => {
      if (!sectionAllowed(section, board) || padHidden(section)) setSection("dashboard");
    }, [section, board, padSupported, bridgeTick]);
    const tree = /*#__PURE__*/React.createElement(React.Fragment, null, /*#__PURE__*/React.createElement(DesktopTopBar, {
      sections: sectionDefs,
      active: section,
      onSelect: setSection,
      connected: connected,
      connecting: connecting,
      onTogglePair: togglePair,
      autoConnect: autoConnect,
      setAutoConnect: setAutoConnect,
      onOpenSettings: () => setSection("settings"),
      zoom: uiZoom,
      setZoom: setUiZoom
      // Board picker — lists the registry's OFFERED boards (same flag as the
      // wizard) once the live roster arrives; until then the bar shows its
      // plain status chip.
      ,
      renderPicker: BoardPicker && (chip => /*#__PURE__*/React.createElement(BoardPicker, _extends({}, chip, {
        roster: boardRoster,
        active: board,
        switching: boardSwitching,
        onSelect: selectBoard
      })))
    }), /*#__PURE__*/React.createElement("main", {
      id: "desktop-main",
      className: "desktop-main"
    }, section === "dashboard" && DashboardPage ? /*#__PURE__*/React.createElement("div", {
      className: "workspace",
      "data-section": "dashboard",
      style: {
        paddingBottom: 0
      }
    }, /*#__PURE__*/React.createElement(DashboardPage, ctx)) : section === "typing" && TypingPage
    // 1460, not 1480: this page scrolls, so leave room for the scrollbar or it also scrolls sideways.
    ? /*#__PURE__*/React.createElement("div", {
      className: "workspace",
      "data-section": "typing",
      style: {
        width: 1460,
        paddingBottom: 0
      }
    }, /*#__PURE__*/React.createElement(TypingPage, ctx)) : /*#__PURE__*/React.createElement(Workspace, {
      section: section,
      widgets: WIDGETS[section] || [],
      ctx: ctx
    })), UnsupportedNotices && /*#__PURE__*/React.createElement(UnsupportedNotices, {
      notices: boardNotices,
      onDismiss: dismissBoardNotice
    }), /*#__PURE__*/React.createElement(ThemePopup, {
      open: themeOpen,
      onClose: () => setThemeOpen(false),
      theme: theme,
      setTheme: setTheme
    }), SetupWizard && /*#__PURE__*/React.createElement(SetupWizard, {
      open: wizardOpen,
      onClose: closeWizard,
      ctx: ctx
    }), BoardSubmit && /*#__PURE__*/React.createElement(BoardSubmit, {
      open: submitOpen,
      onClose: () => setSubmitOpen(false)
    }), /*#__PURE__*/React.createElement(UpdateGate, {
      gate: updGate,
      onChoose: chooseAutoUpdate,
      onDismiss: dismissUpdate,
      onRetry: retryUpdate
    }));

    // Provide the capability context for the next wave of workspaces. When the
    // context module is missing the tree renders bare — identical to before.
    return BoardContext && boardCtx ? /*#__PURE__*/React.createElement(BoardContext.Provider, {
      value: boardCtx
    }, tree) : tree;
  }
  const Stat = ({
    label,
    value
  }) => /*#__PURE__*/React.createElement("div", {
    className: "flex items-baseline gap-1.5 px-3 py-1.5 rounded-xl border border-[var(--line)] bg-white/[0.02]"
  }, /*#__PURE__*/React.createElement("span", {
    className: "font-mono text-[9px] uppercase tracking-[0.22em] text-[var(--text-faint)]"
  }, label), /*#__PURE__*/React.createElement("span", {
    className: "font-mono text-[12px] text-[var(--text)]"
  }, value));
  ReactDOM.createRoot(document.getElementById("root")).render(/*#__PURE__*/React.createElement(App, null));
})();