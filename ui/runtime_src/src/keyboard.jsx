(() => {
/* WIN60 HE keyboard visualization with per-key live actuation. */
const { useState, useEffect, useRef, useMemo } = React;

/* 60% ANSI layout — each row totals 60 cols (each 0.25u = 1 col). */
/* Each entry: [label, units, code, fn?] — `units` is in 0.25u increments. */
/* FN-layer labels transcribed from the Aula Win60 HE box —
   "Magnetic Switch Keyboard · 30 Seconds Quick Operation Guide". */
const KB_ROWS = [
  [
    ["Esc", 4, "Escape", "`~"], ["1!", 4, "1", "F1"], ["2@", 4, "2", "F2"], ["3#", 4, "3", "F3"], ["$4", 4, "4", "F4"],
    ["5%", 4, "5", "F5"], ["6^", 4, "6", "F6"], ["7&", 4, "7", "F7"], ["8*", 4, "8", "F8"], ["9(", 4, "9", "F9"],
    ["0)", 4, "0", "F10"], ["-_", 4, "Minus", "F11"], ["=+", 4, "Equal", "F12"], ["Back", 8, "Backspace", "Color"]
  ],
  [
    ["Tab", 6, "Tab", "Light FX"], ["Q", 4, "Q", ""], ["W", 4, "W", "↑"], ["E", 4, "E", "Vol−"], ["R", 4, "R", "Vol+"],
    ["T", 4, "T", "Prev"], ["Y", 4, "Y", "Next"], ["U", 4, "U", "Play"], ["I", 4, "I", ""], ["O", 4, "O", "Mail"],
    ["P", 4, "P", "Home"], ["{[", 4, "Lbr", ""], ["}]", 4, "Rbr", ""], ["\\|", 6, "Bsl", ""]
  ],
  [
    ["Caps", 7, "Caps"], ["A", 4, "A", "←"], ["S", 4, "S", "↓"], ["D", 4, "D", "→"], ["F", 4, "F", "Brt+"],
    ["G", 4, "G", "Brt−"], ["H", 4, "H", ""], ["J", 4, "J", ""], ["K", 4, "K", ""], ["L", 4, "L", ""],
    [";:", 4, "Semi", "Ins"], ["'\"", 4, "Quot", ""], ["Enter", 9, "Enter", ""]
  ],
  [
    ["L-Shift", 9, "LShift"], ["Z", 4, "Z", "Win"], ["X", 4, "X", "Mac"], ["C", 4, "C", ""], ["V", 4, "V", ""],
    ["B", 4, "B", ""], ["N", 4, "N", "Reset"], ["M", 4, "M", "End"], [",<", 4, "Comma", "PgUp"], [".>", 4, "Dot", "PgDn"],
    ["/?", 4, "Slash", "Del"], ["R-Shift", 11, "RShift"]
  ],
  [
    ["L-Ctrl", 5, "LCtrl"], ["L-Win", 5, "LWin", "WinLk"], ["L-Alt", 5, "LAlt"], ["Space", 25, "Space"],
    ["R-Alt", 5, "RAlt"], ["Menu", 5, "Menu"], ["R-Ctrl", 5, "RCtrl"], ["Fn", 5, "Fn", "Fn"]
  ]
];

/* 68-key (65 %) layout of the WIN 68 HE / WIN 68 HE Max: the 60 % block plus
   a right-hand Ins/Del/PgUp/PgDn column and arrows; a shorter right Shift and
   three 1u keys right of Space (no Menu). Each row totals 64 cols. Codes are
   the design codes device_state.WEB_TO_DESIGN gives these keys. FN labels
   are only the number row: the rest of the WIN 68 FN layer is not
   transcribed (the Win60 ones were arrows/media that the 68 has physically). */
const KB_ROWS_68 = [
  [
    ["Esc", 4, "Escape", "`~"], ["1!", 4, "1", "F1"], ["2@", 4, "2", "F2"], ["3#", 4, "3", "F3"], ["$4", 4, "4", "F4"],
    ["5%", 4, "5", "F5"], ["6^", 4, "6", "F6"], ["7&", 4, "7", "F7"], ["8*", 4, "8", "F8"], ["9(", 4, "9", "F9"],
    ["0)", 4, "0", "F10"], ["-_", 4, "Minus", "F11"], ["=+", 4, "Equal", "F12"], ["Back", 8, "Backspace", ""],
    ["Ins", 4, "Ins", ""]
  ],
  [
    ["Tab", 6, "Tab", ""], ["Q", 4, "Q", ""], ["W", 4, "W", ""], ["E", 4, "E", ""], ["R", 4, "R", ""],
    ["T", 4, "T", ""], ["Y", 4, "Y", ""], ["U", 4, "U", ""], ["I", 4, "I", ""], ["O", 4, "O", ""],
    ["P", 4, "P", ""], ["{[", 4, "Lbr", ""], ["}]", 4, "Rbr", ""], ["\\|", 6, "Bsl", ""], ["Del", 4, "Del", ""]
  ],
  [
    ["Caps", 7, "Caps"], ["A", 4, "A", ""], ["S", 4, "S", ""], ["D", 4, "D", ""], ["F", 4, "F", ""],
    ["G", 4, "G", ""], ["H", 4, "H", ""], ["J", 4, "J", ""], ["K", 4, "K", ""], ["L", 4, "L", ""],
    [";:", 4, "Semi", ""], ["'\"", 4, "Quot", ""], ["Enter", 9, "Enter", ""], ["PgUp", 4, "PgUp", ""]
  ],
  [
    ["L-Shift", 9, "LShift"], ["Z", 4, "Z", ""], ["X", 4, "X", ""], ["C", 4, "C", ""], ["V", 4, "V", ""],
    ["B", 4, "B", ""], ["N", 4, "N", ""], ["M", 4, "M", ""], [",<", 4, "Comma", ""], [".>", 4, "Dot", ""],
    ["/?", 4, "Slash", ""], ["R-Shift", 7, "RShift"], ["↑", 4, "Up", ""], ["PgDn", 4, "PgDn", ""]
  ],
  [
    ["L-Ctrl", 5, "LCtrl"], ["L-Win", 5, "LWin", ""], ["L-Alt", 5, "LAlt"], ["Space", 25, "Space"],
    ["R-Alt", 4, "RAlt"], ["Fn", 4, "Fn", "Fn"], ["R-Ctrl", 4, "RCtrl"],
    ["←", 4, "Left", ""], ["↓", 4, "Down", ""], ["→", 4, "Right", ""]
  ]
];

/* 69-key UK ISO (KP-TE153) and the two 75 % boards. Plain JSON literals
   (tests/test_ui_layouts.py reads them). A fifth element "tall" makes a key
   span into the row below (ISO Enter); ["", units, ""] is a spacer. */
const KB_ROWS_69_ISO = [
  [
    ["Esc", 4, "Escape", "`~"], ["1!", 4, "1", "F1"], ["2@", 4, "2", "F2"], ["3#", 4, "3", "F3"], ["$4", 4, "4", "F4"], ["5%", 4, "5", "F5"], ["6^", 4, "6", "F6"], ["7&", 4, "7", "F7"], ["8*", 4, "8", "F8"], ["9(", 4, "9", "F9"], ["0)", 4, "0", "F10"], ["-_", 4, "Minus", "F11"], ["=+", 4, "Equal", "F12"], ["Back", 8, "Backspace", ""], ["Home", 4, "Home", ""]
  ],
  [
    ["Tab", 6, "Tab", ""], ["Q", 4, "Q", ""], ["W", 4, "W", ""], ["E", 4, "E", ""], ["R", 4, "R", ""], ["T", 4, "T", ""], ["Y", 4, "Y", ""], ["U", 4, "U", ""], ["I", 4, "I", ""], ["O", 4, "O", ""], ["P", 4, "P", ""], ["{[", 4, "Lbr", ""], ["}]", 4, "Rbr", ""], ["Enter", 6, "Enter", "", "tall"], ["Del", 4, "Del", ""]
  ],
  [
    ["Caps", 6, "Caps", ""], ["A", 4, "A", ""], ["S", 4, "S", ""], ["D", 4, "D", ""], ["F", 4, "F", ""], ["G", 4, "G", ""], ["H", 4, "H", ""], ["J", 4, "J", ""], ["K", 4, "K", ""], ["L", 4, "L", ""], [";:", 4, "Semi", ""], ["'\"", 4, "Quot", ""], ["#~", 4, "Bsl", ""], ["", 6, ""], ["PgUp", 4, "PgUp", ""]
  ],
  [
    ["L-Shift", 5, "LShift", ""], ["\\|", 4, "IntlBsl", ""], ["Z", 4, "Z", ""], ["X", 4, "X", ""], ["C", 4, "C", ""], ["V", 4, "V", ""], ["B", 4, "B", ""], ["N", 4, "N", ""], ["M", 4, "M", ""], [",<", 4, "Comma", ""], [".>", 4, "Dot", ""], ["/?", 4, "IntlRo", ""], ["R-Shift", 7, "RShift", ""], ["↑", 4, "Up", ""], ["PgDn", 4, "PgDn", ""]
  ],
  [
    ["L-Ctrl", 5, "LCtrl", ""], ["L-Win", 5, "LWin", ""], ["L-Alt", 5, "LAlt", ""], ["Space", 25, "Space", ""], ["R-Alt", 4, "RAlt", ""], ["Fn", 4, "Fn", "Fn"], ["R-Ctrl", 4, "RCtrl", ""], ["←", 4, "Left", ""], ["↓", 4, "Down", ""], ["→", 4, "Right", ""]
  ]
];

/* AULA F75 HE (80 keys, End by the arrows). */
const KB_ROWS_75 = [
  [
    ["Esc", 4, "Escape", ""], ["", 4, ""], ["F1", 4, "F1", ""], ["F2", 4, "F2", ""], ["F3", 4, "F3", ""], ["F4", 4, "F4", ""], ["", 2, ""], ["F5", 4, "F5", ""], ["F6", 4, "F6", ""], ["F7", 4, "F7", ""], ["F8", 4, "F8", ""], ["", 2, ""], ["F9", 4, "F9", ""], ["F10", 4, "F10", ""], ["F11", 4, "F11", ""], ["F12", 4, "F12", ""], ["", 4, ""]
  ],
  [
    ["`~", 4, "Grave", ""], ["1!", 4, "1", "F1"], ["2@", 4, "2", "F2"], ["3#", 4, "3", "F3"], ["$4", 4, "4", "F4"], ["5%", 4, "5", "F5"], ["6^", 4, "6", "F6"], ["7&", 4, "7", "F7"], ["8*", 4, "8", "F8"], ["9(", 4, "9", "F9"], ["0)", 4, "0", "F10"], ["-_", 4, "Minus", "F11"], ["=+", 4, "Equal", "F12"], ["Back", 8, "Backspace", ""], ["Del", 4, "Del", ""]
  ],
  [
    ["Tab", 6, "Tab", ""], ["Q", 4, "Q", ""], ["W", 4, "W", ""], ["E", 4, "E", ""], ["R", 4, "R", ""], ["T", 4, "T", ""], ["Y", 4, "Y", ""], ["U", 4, "U", ""], ["I", 4, "I", ""], ["O", 4, "O", ""], ["P", 4, "P", ""], ["{[", 4, "Lbr", ""], ["}]", 4, "Rbr", ""], ["\\|", 6, "Bsl", ""], ["PgUp", 4, "PgUp", ""]
  ],
  [
    ["Caps", 7, "Caps", ""], ["A", 4, "A", ""], ["S", 4, "S", ""], ["D", 4, "D", ""], ["F", 4, "F", ""], ["G", 4, "G", ""], ["H", 4, "H", ""], ["J", 4, "J", ""], ["K", 4, "K", ""], ["L", 4, "L", ""], [";:", 4, "Semi", ""], ["'\"", 4, "Quot", ""], ["Enter", 9, "Enter", ""], ["PgDn", 4, "PgDn", ""]
  ],
  [
    ["L-Shift", 9, "LShift", ""], ["Z", 4, "Z", ""], ["X", 4, "X", ""], ["C", 4, "C", ""], ["V", 4, "V", ""], ["B", 4, "B", ""], ["N", 4, "N", ""], ["M", 4, "M", ""], [",<", 4, "Comma", ""], [".>", 4, "Dot", ""], ["/?", 4, "Slash", ""], ["R-Shift", 7, "RShift", ""], ["↑", 4, "Up", ""], ["End", 4, "End", ""]
  ],
  [
    ["L-Ctrl", 5, "LCtrl", ""], ["L-Win", 5, "LWin", ""], ["L-Alt", 5, "LAlt", ""], ["Space", 25, "Space", ""], ["Fn", 6, "Fn", "Fn"], ["R-Ctrl", 6, "RCtrl", ""], ["←", 4, "Left", ""], ["↓", 4, "Down", ""], ["→", 4, "Right", ""]
  ]
];

/* AULA F75 Tri-Mode (81 keys). */
const KB_ROWS_75_TRI = [
  [
    ["Esc", 4, "Escape", ""], ["", 4, ""], ["F1", 4, "F1", ""], ["F2", 4, "F2", ""], ["F3", 4, "F3", ""], ["F4", 4, "F4", ""], ["", 2, ""], ["F5", 4, "F5", ""], ["F6", 4, "F6", ""], ["F7", 4, "F7", ""], ["F8", 4, "F8", ""], ["", 2, ""], ["F9", 4, "F9", ""], ["F10", 4, "F10", ""], ["F11", 4, "F11", ""], ["F12", 4, "F12", ""], ["", 4, ""]
  ],
  [
    ["`~", 4, "Grave", ""], ["1!", 4, "1", "F1"], ["2@", 4, "2", "F2"], ["3#", 4, "3", "F3"], ["$4", 4, "4", "F4"], ["5%", 4, "5", "F5"], ["6^", 4, "6", "F6"], ["7&", 4, "7", "F7"], ["8*", 4, "8", "F8"], ["9(", 4, "9", "F9"], ["0)", 4, "0", "F10"], ["-_", 4, "Minus", "F11"], ["=+", 4, "Equal", "F12"], ["Back", 8, "Backspace", ""], ["Del", 4, "Del", ""]
  ],
  [
    ["Tab", 6, "Tab", ""], ["Q", 4, "Q", ""], ["W", 4, "W", ""], ["E", 4, "E", ""], ["R", 4, "R", ""], ["T", 4, "T", ""], ["Y", 4, "Y", ""], ["U", 4, "U", ""], ["I", 4, "I", ""], ["O", 4, "O", ""], ["P", 4, "P", ""], ["{[", 4, "Lbr", ""], ["}]", 4, "Rbr", ""], ["\\|", 6, "Bsl", ""], ["PgUp", 4, "PgUp", ""]
  ],
  [
    ["Caps", 7, "Caps", ""], ["A", 4, "A", ""], ["S", 4, "S", ""], ["D", 4, "D", ""], ["F", 4, "F", ""], ["G", 4, "G", ""], ["H", 4, "H", ""], ["J", 4, "J", ""], ["K", 4, "K", ""], ["L", 4, "L", ""], [";:", 4, "Semi", ""], ["'\"", 4, "Quot", ""], ["Enter", 9, "Enter", ""], ["PgDn", 4, "PgDn", ""]
  ],
  [
    ["L-Shift", 9, "LShift", ""], ["Z", 4, "Z", ""], ["X", 4, "X", ""], ["C", 4, "C", ""], ["V", 4, "V", ""], ["B", 4, "B", ""], ["N", 4, "N", ""], ["M", 4, "M", ""], [",<", 4, "Comma", ""], [".>", 4, "Dot", ""], ["/?", 4, "Slash", ""], ["R-Shift", 7, "RShift", ""], ["↑", 4, "Up", ""], ["", 4, ""]
  ],
  [
    ["L-Ctrl", 4, "LCtrl", ""], ["L-Win", 4, "LWin", ""], ["L-Alt", 4, "LAlt", ""], ["Space", 24, "Space", ""], ["R-Alt", 4, "RAlt", ""], ["Menu", 4, "Menu", ""], ["R-Ctrl", 4, "RCtrl", ""], ["Fn", 4, "Fn", "Fn"], ["←", 4, "Left", ""], ["↓", 4, "Down", ""], ["→", 4, "Right", ""]
  ]
];

/* Board layouts. The active one follows get_board().active.uiLayout (set by
   app.jsx through setLayout); KeyboardPanel re-renders on a change, and
   window.AetherKeyboard.KB_ROWS always returns the ACTIVE rows (keys only,
   no spacers). ALL_ROWS is every layout's keys, one entry per code (the first
   wins), for label lookups that must work on any board. */
const LAYOUTS = {
  "60": { rows: KB_ROWS, cols: 60 },
  "68": { rows: KB_ROWS_68, cols: 64 },
  "69-iso": { rows: KB_ROWS_69_ISO, cols: 64 },
  "75": { rows: KB_ROWS_75, cols: 64 },
  "75-tri": { rows: KB_ROWS_75_TRI, cols: 64 }
};
const keysOnly = (rows) => rows.map(row => row.filter(k => k[2]));
let activeLayoutId = "60";
const layoutSubs = new Set();
const setLayout = (id) => {
  const next = LAYOUTS[id] ? id : "60";
  if (next === activeLayoutId) return;
  activeLayoutId = next;
  layoutSubs.forEach(fn => { try { fn(); } catch (e) {} });
};
const useLayout = () => {
  const [, force] = useState(0);
  useEffect(() => {
    const fn = () => force(n => n + 1);
    layoutSubs.add(fn);
    return () => { layoutSubs.delete(fn); };
  }, []);
  return LAYOUTS[activeLayoutId];
};
const ALL_ROWS = (() => {
  const seen = new Set();
  return keysOnly(Object.values(LAYOUTS).flatMap(l => l.rows))
    .map(row => row.filter(k => !seen.has(k[2]) && seen.add(k[2])));
})();
const PILL_FALLBACK_CTX = React.createContext(null);

/* Compute a fractional width string given units in 0.25u increments out of 60 cols. */
const ufrac = (u) => `${(u / 60) * 100}%`;

/* The travel fill and the actuation tick share ONE scale (mm of the key's full
   height), so the fill crosses the tick exactly when depth >= actuationPoint,
   i.e. when the key would actuate. */
const TRAVEL_SCALE_MM = 4;
const tickPct = (mm) => Math.max(0, Math.min(100, (mm / TRAVEL_SCALE_MM) * 100));

const Key = React.memo(({
  label, units, code, fnLabel,
  tall = false,            // spans into the row below (ISO Enter)
  layer = "default",     // default | fn
  depth = 0,
  actuationPoint = 1.70,
  rtPress = 0.05,
  rtRelease = 0.05,
  selected = false,
  highlighted = false,
  mode = "keymap",
  calibrating = false,
  calibrated = false,
  ledColor = null,
  onClick = () => {},
  onMouseDown = () => {},
  onMouseEnter = () => {},
  onContextMenu = () => {},
}) => {
  const actuated = depth >= actuationPoint && actuationPoint > 0;
  const progress = Math.min(1, depth / TRAVEL_SCALE_MM);

  // Background depending on mode. In lighting mode each key shows its real
  // color (effect foreground, or the background color underneath) at FULL
  // strength — so a key lit with the effect color and a key showing only the
  // background read at the same brightness. Near-black (an "off"/background
  // color) falls back to the faint unlit surface instead of a black box.
  let bg = "rgba(255,255,255,0.025)";
  if (mode === "lighting" && ledColor) {
    const hx = String(ledColor).replace("#", "");
    const r = parseInt(hx.slice(0, 2), 16) || 0;
    const g = parseInt(hx.slice(2, 4), 16) || 0;
    const b = parseInt(hx.slice(4, 6), 16) || 0;
    const lum = 0.299 * r + 0.587 * g + 0.114 * b;
    // Lower threshold + brighter top stop so dim animation frames still show
    // their color (not the unlit surface). cc -> ff at top makes the keycap
    // read at the LED's intended brightness instead of a darkened gradient.
    bg = lum < 6
      ? "rgba(255,255,255,0.025)"
      : `linear-gradient(180deg, ${ledColor}, ${ledColor})`;
  }

  // Two-line labels (e.g. "1!" -> shifted/unshifted stack)
  const lines = label.length === 2 && !/^[a-zA-Z]+$/.test(label) && !/^F\d$/.test(label)
      ? [label[0], label[1]]
      : null;

  // Actuation keys carry a value and a mark, so the legend is one line at the
  // top: a two-character key shows its digit, else its unshifted character.
  const displayLabel = layer === "fn" && fnLabel ? fnLabel
    : mode === "actuation" && lines ? (lines.find(c => /[0-9]/.test(c)) || lines[0]) : label;
  const displayLines = layer === "fn" || mode === "actuation" ? null : lines;

  return (
    <button
      onClick={onClick}
      onMouseDown={onMouseDown}
      onMouseEnter={onMouseEnter}
      onDragStart={(e) => e.preventDefault()}
      draggable={false}
      onContextMenu={(e) => { e.preventDefault(); onContextMenu(e); }}
      style={{
        gridColumn: `span ${units}`,
        // two 46px rows plus the 3px gap; the margin keeps this row 46px
        ...(tall ? { height: 95, marginBottom: -49 } : null),
        background: calibrated ? "linear-gradient(180deg, #10b98133, #10b98119)" : bg,
      }}
      data-code={code}
      className={`relative rounded-[5px] border text-left
                  px-1.5 pt-1 pb-0.5 h-[46px] overflow-hidden
                  transition-[border-color,box-shadow] duration-150
                  ${calibrated
                    ? "border-emerald-400 shadow-[0_0_0_1px_#10b981,0_0_14px_rgba(16,185,129,0.6)]"
                    : calibrating
                      ? "border-amber-400/40 animate-pulse"
                      : selected
                    ? (mode === "lighting"
                        ? "border-white shadow-[0_0_0_2px_#ffffff,0_0_12px_rgba(255,255,255,0.75)]"
                        : "border-[var(--accent)]/80 shadow-[0_0_0_1px_var(--accent),0_0_18px_var(--accent-glow)]")
                    : actuated
                      ? "border-[var(--accent)]/60 shadow-[0_0_14px_var(--accent-glow)]"
                      : highlighted
                        ? "border-[color-mix(in_srgb,var(--accent)_30%,transparent)]"
                        : "border-[var(--line)] hover:border-[color-mix(in_srgb,var(--accent)_30%,transparent)]"
                  }`}>

      {/* Travel fill from bottom */}
      {mode !== "lighting" && depth > 0.02 && (
        <span aria-hidden className="absolute inset-x-0 bottom-0 pointer-events-none"
              style={{
                height: progress * 100 + "%",
                background: actuated
                  ? "linear-gradient(to top, var(--accent), transparent 90%)"
                  : "linear-gradient(to top, rgba(148,163,184,0.18), transparent 90%)",
                opacity: actuated ? 0.45 : 0.55,
                transition: "height 120ms linear",
              }}/>
      )}

      {/* Actuation point: a short line on the right edge at this key's own actuation
          height, clear of the legend and the value at any depth. */}
      {mode === "actuation" && actuationPoint > 0 && (
        <span aria-hidden data-act-tick className="absolute right-0 w-1 h-[3px] pointer-events-none z-[5]"
              style={{
                bottom: tickPct(actuationPoint) + "%",
                background: actuated ? "#ffffff" : "var(--accent)",
                opacity: actuated ? 0.95 : 0.75,
                boxShadow: actuated ? "0 0 6px var(--accent-glow)" : "none",
              }}/>
      )}

      {/* Label */}
      {/* A <button> centres its content, which put the legend on the value. */}
      <div className={`z-10 flex items-start justify-between ${mode === "actuation" ? "absolute top-1 left-1.5" : "relative"}`}>
        {displayLines ? (
          <div className="flex flex-col leading-[1.0]">
            <span className="text-[10px] text-[var(--text)] font-medium">{displayLines[1]}</span>
            <span className="text-[10px] text-[var(--text-dim)] font-medium">{displayLines[0]}</span>
          </div>
        ) : (
          <span className={`text-[11px] font-medium tracking-wide
                            ${layer === "fn" && fnLabel ? "text-[var(--accent)]" : actuated ? "text-white" : "text-[var(--text)]"}`}>
            {displayLabel}
          </span>
        )}
      </div>

      {/* Per-key actuation indicator — large enough to actually read at a
          glance, plus a colored bar whose width = actuationPoint / 4mm so
          you can spot the outliers without squinting. Lower = teal (more
          sensitive), higher = amber (more resistant). */}
      {mode === "actuation" && (
        <>
          {/* null = the keyboard has not reported this key: draw no value. */}
          {actuationPoint != null && (
            <span aria-hidden data-act-bar className="absolute left-1 right-1 bottom-[3px] h-[3px] rounded-sm pointer-events-none z-0"
                  style={{
                    background: `linear-gradient(90deg,
                      hsl(${Math.max(0, 180 - actuationPoint * 45)} 80% 55%) 0%,
                      hsl(${Math.max(0, 180 - actuationPoint * 45)} 80% 55%) ${Math.min(100, (actuationPoint / 4) * 100)}%,
                      rgba(255,255,255,0.06) ${Math.min(100, (actuationPoint / 4) * 100)}%,
                      rgba(255,255,255,0.06) 100%)`,
                  }}/>
          )}
          <div className="absolute bottom-[7px] inset-x-1 z-10 flex items-end justify-between">
            <span className="font-mono text-[10px] font-semibold text-[var(--text)] leading-none">
              {actuationPoint == null ? "—" : actuationPoint.toFixed(2)}
            </span>
            {(rtPress > 0 || rtRelease > 0) && (
              <div className="flex gap-1 leading-none">
                <span className="font-mono text-[8.5px] text-rose-300/90">{rtPress.toFixed(2)}</span>
                <span className="font-mono text-[8.5px] text-emerald-300/90">{rtRelease.toFixed(2)}</span>
              </div>
            )}
          </div>
        </>
      )}

      {/* Live travel readout — always shown in actuation mode so a released key
          reads 0.00 (values under 0.05 mm clamp to 0). */}
      {mode === "actuation" && (
        <span className="absolute top-1 right-1 z-10 font-mono text-[8px] text-[var(--accent)]/90">
          {(depth < 0.05 ? 0 : depth).toFixed(2)}
        </span>
      )}
    </button>
  );
}, (prev, next) => (
  prev.code === next.code &&
  // A board-layout switch keeps the same code with a new width/label
  // (R-Shift is 11 cols on the 60 %, 7 on the 68): compare them too.
  prev.units === next.units &&
  prev.label === next.label &&
  prev.fnLabel === next.fnLabel &&
  prev.tall === next.tall &&
  prev.layer === next.layer &&
  prev.depth === next.depth &&
  prev.actuationPoint === next.actuationPoint &&
  prev.rtPress === next.rtPress &&
  prev.rtRelease === next.rtRelease &&
  prev.selected === next.selected &&
  prev.highlighted === next.highlighted &&
  prev.mode === next.mode &&
  prev.calibrating === next.calibrating &&
  prev.calibrated === next.calibrated &&
  prev.ledColor === next.ledColor
));

/* Top device pill: the active board's short name (desktop.jsx boardChipName
   over the board context), "WIN 60 HE" when either is unavailable. */
const DevicePill = ({ connected }) => {
  const B = window.AetherBoard;
  const bctx = React.useContext((B && B.BoardContext) || PILL_FALLBACK_CTX);
  const D = window.AetherDesktop;
  const name = (D && D.boardChipName) ? D.boardChipName(bctx && bctx.board) : "WIN 60 HE";
  return (
  <div className="flex items-center gap-2 px-4 py-1.5 rounded-md bg-[var(--accent)]/15 border border-[var(--accent)]/40 text-[var(--accent)] shadow-[0_0_18px_var(--accent-glow)] whitespace-nowrap">
    <span className="relative inline-block w-1.5 h-1.5 rounded-full bg-[var(--accent)] pulse-ring text-[var(--accent)]"/>
    <span className="font-display font-semibold tracking-[0.18em] text-[12px]">{name}</span>
    <span className="font-mono text-[9px] uppercase tracking-[0.18em] text-[var(--accent)]/70 ml-1">
      {connected ? "Linked" : "Offline"}
    </span>
  </div>
  );
};

/* The full keyboard panel — handles live actuation telemetry and selection */
const KeyboardPanel = ({
  mode, layer = "default", selectedKeys, setSelectedKeys, actuationPoint, rtPress, rtRelease,
  perKeyOverride, ledMap, accent, leftSlot, rightSlot, showPill = true, compact = false,
  liveDepths = null, calibrating = false, calibratedCodes = null,
  showFooter = true,
}) => {
  const calibSet = calibratedCodes || null;
  const layout = useLayout();
  // Real per-key travel depth (mm), streamed from the board by the HID bridge
  // (App polls api.read_live() while Travel Test is on). When the bridge isn't
  // streaming, every key reads 0 — no simulated motion fighting the hardware.
  const depths = liveDepths || {};
  const _dv = Object.values(depths);
  const liveMax = _dv.length ? Math.max(0, ..._dv) : 0;

  const toggleSelect = (code, e) => {
    setSelectedKeys(prev => {
      const cur = new Set(prev);
      if (e.shiftKey || e.metaKey || e.ctrlKey) {
        cur.has(code) ? cur.delete(code) : cur.add(code);
      } else {
        if (cur.has(code) && cur.size === 1) cur.clear();
        else { cur.clear(); cur.add(code); }
      }
      return cur;
    });
  };

  // Click-and-drag selection: press on a key to start (modifier = add to the
  // current selection, else start fresh), drag across keys to sweep-select.
  const dragging = useRef(false);
  const additive = useRef(false);
  const startDrag = (code, e) => {
    dragging.current = true;
    additive.current = e.shiftKey || e.metaKey || e.ctrlKey;
    setSelectedKeys(prev => {
      const cur = new Set(additive.current ? prev : []);
      if (additive.current && cur.has(code)) cur.delete(code);   // ctrl-click toggles off
      else cur.add(code);
      return cur;
    });
  };
  const dragOver = (code) => {
    if (!dragging.current) return;
    setSelectedKeys(prev => {
      if (prev.has(code)) return prev;
      const cur = new Set(prev); cur.add(code); return cur;
    });
  };
  useEffect(() => {
    const up = () => { dragging.current = false; };
    window.addEventListener("mouseup", up);
    return () => window.removeEventListener("mouseup", up);
  }, []);

  return (
    <div className="relative">
      {/* Device pill centered above (optional) */}
      {showPill && (
        <div className="flex justify-center mb-4">
          <DevicePill connected />
        </div>
      )}

      {/* Side slots + keyboard */}
      <div className="flex items-start justify-center gap-4">
        <div className="shrink-0 w-[110px] pt-2 flex flex-col gap-1.5">
          {leftSlot}
        </div>

        {/* Keyboard board */}
        <div className="relative w-full max-w-[960px] rounded-2xl border border-[var(--line)] bg-gradient-to-b from-white/[0.025] to-black/30 p-3.5 shadow-[0_24px_60px_-24px_rgba(0,0,0,0.8)]">
          <span className="pointer-events-none absolute -top-px left-12 right-12 h-px bg-gradient-to-r from-transparent via-white/15 to-transparent" />
          <div className="flex flex-col gap-[3px]">
            {layout.rows.map((row, ri) => (
              <div key={ri} className="grid w-full gap-[3px]" style={{ gridTemplateColumns: `repeat(${layout.cols}, minmax(0, 1fr))` }}>
                {row.map(([label, units, code, fnLabel, tall], ki) => {
                  if (!code) return <div key={"gap" + ki} aria-hidden style={{ gridColumn: `span ${units}` }}/>;
                  const override = perKeyOverride?.[code] || {};
                  return (
                    <Key
                      key={code}
                      label={label} units={units} code={code} fnLabel={fnLabel}
                      tall={tall === "tall"}
                      layer={layer}
                      depth={depths[code] || 0}
                      actuationPoint={override.actuation ?? actuationPoint}
                      rtPress={override.rtPress ?? rtPress}
                      rtRelease={override.rtRelease ?? rtRelease}
                      selected={selectedKeys.has(code)}
                      mode={mode}
                      calibrating={calibrating}
                      calibrated={!!(calibSet && calibSet.has(code))}
                      ledColor={ledMap?.[code] || null}
                      onMouseDown={(e) => startDrag(code, e)}
                      onMouseEnter={() => dragOver(code)}
                      onContextMenu={() => setSelectedKeys(prev => {
                        if (!prev.has(code)) return prev;
                        const cur = new Set(prev); cur.delete(code); return cur;
                      })}
                    />
                  );
                })}
              </div>
            ))}
          </div>
        </div>

        <div className="shrink-0 w-[110px] pt-2 flex flex-col gap-1.5 items-end">
          {/* During Travel Test show the live deepest press; otherwise nothing
              here (the actuation point is already in the hero badge + per key). */}
          {mode === "actuation" && liveDepths && (
            <span className="font-mono text-[10px] uppercase tracking-[0.18em] text-[var(--text-faint)] whitespace-nowrap">
              Live · <span className="text-[var(--accent)]">{(liveMax < 0.05 ? 0 : liveMax).toFixed(2)}mm</span>
            </span>
          )}
          {rightSlot}
        </div>
      </div>

      {/* Below-keyboard refresh. showFooter={false} (the Dashboard hero) drops
          it: the hero has its own caption line under the board. */}
      {showFooter && (
      <div className="flex flex-col items-center mt-3 gap-1">
        <button className="grid place-items-center w-7 h-7 rounded-full border border-[var(--line)] bg-white/[0.02] text-[var(--text-dim)] hover:text-[var(--text)] hover:border-[color-mix(in_srgb,var(--accent)_30%,transparent)] transition-colors"
                title="Refresh device state">
          <window.AetherIcons.IRefresh size={13}/>
        </button>
        {mode === "socd" && (
          <span className="font-mono text-[10px] text-[var(--text-faint)] uppercase tracking-[0.18em]">
            Right-click to uncheck all keys
          </span>
        )}
      </div>
      )}
    </div>
  );
};

window.AetherKeyboard = {
  KeyboardPanel, DevicePill, LAYOUTS, ALL_ROWS, setLayout, useLayout,
  get KB_ROWS() { return keysOnly(LAYOUTS[activeLayoutId].rows); },
  get layoutId() { return activeLayoutId; },
};
})();
