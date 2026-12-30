(() => {
  /* ============================================================
     Writing workspace (internal id "typing"): one switch, a moving example of
     what it does, and the settings behind "Options".
     ONE composed page: a single centred column, so nothing can overlap.
     app.jsx renders it instead of a widget desktop.
     Exports window.AetherWorkspaces.TYPING_PAGE.
  
     Writing mode is a system-wide keyboard hook plus a calm keyboard, and it does
     not depend on this page: the page only reads typing_status() (every 2 s while
     mounted) and calls typing_set() from user actions (a click, or the end of a
     slider drag / key press), never from an effect or on leaving the page.
     No typed text ever reaches it, and it has no typing area.
     ============================================================ */
  const {
    useState,
    useEffect,
    useRef
  } = React;
  const POLL_MS = 2000;
  const STEP_MM = 0.1;
  const CHOICES = [{
    id: "ghost",
    label: "Automatically"
  }, {
    id: "tab",
    label: "When I press Tab"
  }];

  /* The example: one word being finished, as it happens in any program. */
  const DEMO = {
    before: "See you ",
    typed: "tomor",
    rest: "row"
  };
  const DEMO_STEPS = ["Type", "Pause", "Press Tab"];
  const DEMO_LETTER_MS = 170;
  const DEMO_HOLD_MS = [0, 1500, 2000]; // how long the pause and the kept word stay (typing: per letter)

  /* The one line under the title: what it is while off, how to turn it off while on, or what is wrong. */
  function statusLine(st, noBridge, problem, toggle) {
    if (noBridge || st && st.supported === false) return {
      text: "Not available in this build of Aether.",
      tone: "dim"
    };
    if (!st) return {
      text: "Checking…",
      tone: "dim"
    };
    if (st.enabled && st.gamePaused) return {
      text: "Paused while you play",
      tone: "warn"
    };
    if (problem) return {
      text: problem,
      tone: "bad"
    };
    if (st.enabled) return {
      text: toggle ? `On. ${toggle} turns it off.` : "On",
      tone: "good"
    };
    return {
      text: toggle ? `Off. ${toggle} turns it on.` : "Off",
      tone: "dim"
    };
  }
  const TONES = {
    good: "text-[var(--accent)]",
    warn: "text-amber-300/90",
    bad: "text-rose-300",
    dim: "text-[var(--text-dim)]"
  };

  /* Visible keyboard focus and reduced motion, for this page only. */
  const PAGE_CSS = `
[data-typing] button:focus-visible, [data-typing] input:focus-visible {
  outline: 2px solid var(--accent); outline-offset: 2px;
}
[data-typing] .w-switch, [data-typing] .w-switch > span { transition: background-color .18s, left .18s, border-color .18s; }
@media (prefers-reduced-motion: reduce) {
  [data-typing] *, [data-typing] .w-switch, [data-typing] .w-switch > span { transition: none !important; animation: none !important; }
}`;

  /* A real switch. `working` shows it has heard the click while the answer is on its way. */
  const Switch = ({
    on,
    onClick,
    label,
    disabled,
    working,
    large
  }) => /*#__PURE__*/React.createElement("button", {
    type: "button",
    role: "switch",
    "aria-checked": !!on,
    "aria-label": label,
    "aria-busy": !!working,
    disabled: disabled,
    onClick: onClick,
    className: `w-switch relative rounded-full border shrink-0 disabled:opacity-40 disabled:cursor-not-allowed
                ${large ? "w-[68px] h-9" : "w-12 h-6"} ${working ? "opacity-70" : ""}
                ${on ? "bg-[var(--accent)]/30 border-[var(--accent)]/60" : "bg-[rgba(5,11,14,0.5)] border-[var(--line)]"}`
  }, /*#__PURE__*/React.createElement("span", {
    className: `absolute top-0.5 rounded-full
                      ${on ? "bg-[var(--accent)] shadow-[0_0_10px_var(--accent-glow)]" : "bg-[var(--text-faint)]"}`,
    style: {
      width: large ? 28 : 18,
      height: large ? 28 : 18,
      left: on ? large ? 36 : 26 : 2
    }
  }));

  /* One row: label and a short caption on the left, its control on the right. */
  const Row = ({
    label,
    caption,
    children,
    id
  }) => /*#__PURE__*/React.createElement("div", {
    className: "flex items-center justify-between gap-4 py-3.5 border-t border-[var(--line)] first:border-t-0",
    "data-row": id
  }, /*#__PURE__*/React.createElement("div", {
    className: "min-w-0"
  }, /*#__PURE__*/React.createElement("div", {
    className: "font-display text-[15px] text-[var(--text)]"
  }, label), caption && /*#__PURE__*/React.createElement("div", {
    className: "font-mono text-[12px] text-[var(--text-dim)] mt-0.5"
  }, caption)), children);

  /* The moving example. It only draws: no bridge, no settings. With reduced motion it does not move: all three
     steps are shown at once, one line each. */
  function Demo({
    auto
  }) {
    const still = useRef(!!window.matchMedia?.("(prefers-reduced-motion: reduce)").matches);
    const [at, setAt] = useState({
      step: 0,
      n: 0
    });
    useEffect(() => {
      if (still.current) return undefined;
      const wait = at.step === 0 ? DEMO_LETTER_MS : DEMO_HOLD_MS[at.step];
      const id = setTimeout(() => setAt(a => {
        if (a.step === 0 && a.n < DEMO.typed.length) return {
          step: 0,
          n: a.n + 1
        };
        return a.step === 2 ? {
          step: 0,
          n: 0
        } : {
          step: a.step + 1,
          n: DEMO.typed.length
        };
      }), wait);
      return () => clearTimeout(id);
    }, [at]);
    const label = auto ? "Example: type tomor and pause. Aether suggests tomorrow. Press Tab to keep it." : "Example: type tomor and pause. Press Tab and Aether finishes tomorrow.";
    const caret = /*#__PURE__*/React.createElement("span", {
      className: "inline-block w-[2px] h-[1em] align-[-0.15em] ml-px bg-[var(--accent)]"
    });
    const text = (step, n) => {
      const offered = step === 1 && auto;
      return /*#__PURE__*/React.createElement(React.Fragment, null, DEMO.before, DEMO.typed.slice(0, n), offered && /*#__PURE__*/React.createElement("span", {
        "data-offer": true,
        className: "rounded-sm bg-[var(--accent)]/35"
      }, DEMO.rest), step === 2 && DEMO.rest, !offered && caret);
    };
    const field = "rounded-lg border border-[var(--line)] bg-[rgba(5,11,14,0.55)] font-mono text-[var(--text)] whitespace-pre";
    const chip = "rounded-md border px-4 py-2 font-display text-[15px] text-center";
    if (still.current) {
      return /*#__PURE__*/React.createElement("figure", {
        className: "glass px-6 py-5 m-0 grid grid-cols-[120px_minmax(0,1fr)] items-center gap-x-4 gap-y-2.5",
        role: "img",
        "aria-label": label,
        "data-demo": "still"
      }, DEMO_STEPS.map((name, i) => /*#__PURE__*/React.createElement(React.Fragment, {
        key: name
      }, /*#__PURE__*/React.createElement("span", {
        "aria-hidden": true,
        className: `${chip} border-[var(--accent)]/50 bg-[var(--accent)]/15 text-[var(--text)]`
      }, name), /*#__PURE__*/React.createElement("div", {
        "aria-hidden": true,
        className: `${field} px-4 py-2 text-[19px]`
      }, text(i, DEMO.typed.length)))));
    }
    return /*#__PURE__*/React.createElement("figure", {
      className: "glass px-6 py-6 flex flex-col items-center gap-5 m-0",
      role: "img",
      "aria-label": label,
      "data-demo": "moving"
    }, /*#__PURE__*/React.createElement("div", {
      "aria-hidden": true,
      className: `${field} w-full px-5 py-4 text-[24px]`
    }, text(at.step, at.n)), /*#__PURE__*/React.createElement("div", {
      "aria-hidden": true,
      className: "flex items-center gap-3"
    }, DEMO_STEPS.map((name, i) => /*#__PURE__*/React.createElement(React.Fragment, {
      key: name
    }, i > 0 && /*#__PURE__*/React.createElement("span", {
      className: "text-[var(--text-dim)]"
    }, "\u2192"), /*#__PURE__*/React.createElement("span", {
      className: `${chip} ${at.step === i ? "border-[var(--accent)] bg-[var(--accent)]/20 text-[var(--text)]" : "border-[var(--line)] text-[var(--text-dim)]"}`
    }, name)))));
  }

  /* ===== the page ===== */
  function TypingPage() {
    const [st, setSt] = useState(null);
    const [noBridge, setNoBridge] = useState(false);
    const [busy, setBusy] = useState(false);
    const [wantOn, setWantOn] = useState(null); // the switch as clicked, until the answer arrives
    const [err, setErr] = useState("");
    const [draft, setDraft] = useState(null); // the slider while it is being moved
    const [open, setOpen] = useState(false); // "Options", closed by default
    const alive = useRef(true);
    const running = useRef(false);
    const generation = useRef(0); // a poll that started before a click must not overwrite its answer
    const held = useRef(false); // a pointer or a key is down on the slider

    useEffect(() => {
      alive.current = true;
      const refresh = () => {
        const api = window.pywebview?.api;
        if (!api || !api.typing_status) {
          setNoBridge(true);
          return;
        }
        setNoBridge(false);
        const asked = generation.current;
        api.typing_status().then(r => {
          if (alive.current && asked === generation.current && r && "supported" in r) setSt(r);
        }).catch(() => {});
      };
      refresh();
      const id = setInterval(refresh, POLL_MS);
      return () => {
        alive.current = false;
        clearInterval(id);
      };
    }, []);

    // Only ever called from a user action.
    const set = async patch => {
      const api = window.pywebview?.api;
      if (!api || !api.typing_set || running.current) return;
      running.current = true;
      generation.current += 1;
      setBusy(true);
      setErr("");
      try {
        const r = await api.typing_set(patch);
        // A refused value comes back without a status: keep the last one and only say why.
        if (alive.current && r && "supported" in r) setSt(r);
        if (alive.current && r && r.ok === false) setErr(r.error || "That did not work.");
      } catch (e) {
        if (alive.current) setErr(String(e));
      }
      generation.current += 1;
      running.current = false;
      if (alive.current) {
        setBusy(false);
        setWantOn(null);
        setDraft(null);
      }
    };
    const usable = !!st && st.supported !== false && !noBridge;
    const enabled = usable && !!st.enabled;
    const shownOn = wantOn === null ? enabled : wantOn; // reacts at once; goes back if turning on failed
    const opts = st && st.options || {};
    const lights = opts.lights || {};
    const range = st && st.actuationRange || {
      min: 0.5,
      max: 3.4
    };
    const mm = typeof opts.actuationMm === "number" ? opts.actuationMm : null;
    const shownMm = draft !== null ? draft : mm;
    const toggle = st && st.fnKeys === "applied" && st.toggleKey || null; // named only while it works
    const problem = err || st && st.error || "";
    const line = statusLine(st, noBridge, problem, toggle);
    const choice = st && st.mode || "ghost";
    // What the connected board can do here (null: no board). Off the WIN 60 HE there is no key feel and no Fn
    // shortcut, and some boards (the dongles) get no key lights: those controls are shown as not available.
    const avail = st && st.available || null;
    const noFeel = !!avail && avail.actuation === false;
    const noLights = !!avail && avail.lights === false;
    const noShortcut = !!avail && avail.fnKeys === false && !(st && st.fnKeys === "applied");
    const missing = [noFeel && "key feel", noShortcut && "Fn shortcut", noLights && "key lights"].filter(Boolean);
    const commitSlider = () => {
      held.current = false;
      if (draft !== null && mm !== null && Math.abs(draft - mm) > 0.001) set({
        actuationMm: draft
      });else setDraft(null);
    };
    const pickChoice = id => {
      if (usable && id !== choice) set({
        mode: id
      });
    };
    const onChoiceKey = e => {
      const i = CHOICES.findIndex(c => c.id === choice);
      const next = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
      if (!next) return;
      e.preventDefault();
      pickChoice(CHOICES[(i + next + CHOICES.length) % CHOICES.length].id);
    };
    const pct = shownMm === null ? 0 : (shownMm - range.min) / (range.max - range.min) * 100;
    return /*#__PURE__*/React.createElement("div", {
      className: "px-6 pt-8 pb-12 flex justify-center",
      "data-typing": true
    }, /*#__PURE__*/React.createElement("style", null, PAGE_CSS), /*#__PURE__*/React.createElement("div", {
      className: "w-full max-w-[640px] flex flex-col gap-5"
    }, /*#__PURE__*/React.createElement("div", {
      className: "flex items-center justify-between gap-6"
    }, /*#__PURE__*/React.createElement("div", {
      className: "min-w-0 flex flex-col gap-1.5"
    }, /*#__PURE__*/React.createElement("h1", {
      className: "font-title uppercase text-[32px] leading-none tracking-[0.04em] text-[var(--text)]"
    }, "Writing mode"), /*#__PURE__*/React.createElement("div", {
      className: "font-display text-[16px] text-[var(--text)]"
    }, "Finishes your words, in any program."), /*#__PURE__*/React.createElement("div", {
      role: "status",
      "aria-live": "polite",
      title: line.text,
      className: `font-mono text-[13px] ${TONES[line.tone]}`
    }, line.text)), /*#__PURE__*/React.createElement(Switch, {
      large: true,
      on: shownOn,
      disabled: !usable,
      working: wantOn !== null && busy,
      label: "Writing mode",
      onClick: () => {
        setWantOn(!shownOn);
        set({
          enabled: !shownOn
        });
      }
    })), /*#__PURE__*/React.createElement(Demo, {
      key: choice,
      auto: choice !== "tab"
    }), missing.length > 0 && usable && /*#__PURE__*/React.createElement("p", {
      className: "m-0 text-center font-mono text-[13px] text-[var(--text-dim)]",
      "data-missing": true
    }, "Not available on this keyboard: ", missing.join(", "), ". Suggestions work as usual."), /*#__PURE__*/React.createElement("p", {
      className: "m-0 text-center font-mono text-[13px] text-[var(--text)]"
    }, "Turn it off before typing a password. Nothing you type is saved."), /*#__PURE__*/React.createElement("section", {
      className: "glass px-5 py-1",
      "aria-label": "Options"
    }, /*#__PURE__*/React.createElement("button", {
      type: "button",
      "aria-expanded": open,
      "aria-controls": "writing-options",
      onClick: () => setOpen(!open),
      className: "w-full flex items-center justify-between py-3.5 font-display text-[15px] text-[var(--text)]"
    }, "Options", /*#__PURE__*/React.createElement("span", {
      "aria-hidden": true,
      className: "inline-block leading-none text-[20px] text-[var(--text-dim)]",
      style: {
        transform: open ? "rotate(90deg)" : "none"
      }
    }, "\u203A")), open && /*#__PURE__*/React.createElement("div", {
      id: "writing-options",
      className: "border-t border-[var(--line)]"
    }, /*#__PURE__*/React.createElement(Row, {
      id: "suggestions",
      label: "Show suggestions"
    }, /*#__PURE__*/React.createElement("div", {
      role: "radiogroup",
      "aria-label": "Show suggestions",
      onKeyDown: onChoiceKey,
      className: "flex rounded-lg border border-[var(--line)] overflow-hidden"
    }, CHOICES.map(c => {
      const on = choice === c.id;
      return /*#__PURE__*/React.createElement("button", {
        key: c.id,
        type: "button",
        role: "radio",
        "aria-checked": on,
        disabled: !usable,
        tabIndex: on ? 0 : -1,
        onClick: () => pickChoice(c.id),
        className: `px-3.5 h-9 font-display text-[13px] disabled:opacity-40 disabled:cursor-not-allowed
                                    ${on ? "bg-[var(--accent)]/20 text-[var(--text)]" : "bg-white/[0.02] text-[var(--text-dim)]"}`
      }, c.label);
    }))), /*#__PURE__*/React.createElement(Row, {
      id: "feel",
      label: "How far to press keys",
      caption: noFeel ? "Not available on this keyboard" : undefined
    }, /*#__PURE__*/React.createElement("div", {
      className: "flex items-center gap-3 shrink-0"
    }, /*#__PURE__*/React.createElement("span", {
      className: "font-mono text-[12px] text-[var(--text-dim)]"
    }, "Short"), /*#__PURE__*/React.createElement("input", {
      type: "range",
      className: "aether w-[170px]",
      "aria-label": "How far to press keys",
      min: range.min,
      max: range.max,
      step: STEP_MM,
      value: shownMm === null ? range.min : shownMm,
      disabled: !usable || mm === null || noFeel,
      "aria-valuetext": shownMm === null ? "" : `${shownMm.toFixed(1)} millimetres`,
      style: {
        "--pct": pct + "%"
      },
      onPointerDown: () => {
        held.current = true;
      },
      onKeyDown: () => {
        held.current = true;
      },
      onChange: e => {
        const v = Math.round(parseFloat(e.target.value) * 10) / 10;
        setDraft(v);
        // A change with no pointer or key down (an assistive tool): that is the whole gesture.
        if (!held.current && mm !== null && Math.abs(v - mm) > 0.001) set({
          actuationMm: v
        });
      },
      onPointerUp: commitSlider,
      onPointerCancel: commitSlider,
      onKeyUp: commitSlider
    }), /*#__PURE__*/React.createElement("span", {
      className: "font-mono text-[12px] text-[var(--text-dim)]"
    }, "Deep"), /*#__PURE__*/React.createElement("span", {
      className: "w-[60px] text-right font-mono text-[13px] text-[var(--text)]"
    }, shownMm === null ? "–" : `${shownMm.toFixed(1)} mm`))), /*#__PURE__*/React.createElement(Row, {
      id: "hints",
      label: "Light up likely next keys",
      caption: noLights ? "Not available on this keyboard" : undefined
    }, /*#__PURE__*/React.createElement(Switch, {
      on: usable && !noLights && lights.suggestions === true,
      disabled: !usable || noLights,
      label: "Light up likely next keys",
      onClick: () => set({
        lights: {
          suggestions: lights.suggestions !== true
        }
      })
    })), /*#__PURE__*/React.createElement(Row, {
      id: "secrets",
      label: "Double-check before sending",
      caption: "Private or rude: press Enter twice"
    }, /*#__PURE__*/React.createElement(Switch, {
      on: usable && opts.guard !== false,
      disabled: !usable,
      label: "Double-check before sending",
      onClick: () => set({
        guard: opts.guard === false
      })
    })), /*#__PURE__*/React.createElement(Row, {
      id: "shortcut",
      label: "Keyboard shortcut",
      caption: noShortcut ? "Not available on this keyboard" : "Uses two Fn keys"
    }, /*#__PURE__*/React.createElement(Switch, {
      on: usable && !noShortcut && opts.fnKeys !== false,
      disabled: !usable || noShortcut,
      label: "Keyboard shortcut",
      onClick: () => set({
        fnKeys: opts.fnKeys === false
      })
    }))))));
  }
  window.AetherWorkspaces = window.AetherWorkspaces || {};
  window.AetherWorkspaces.TYPING_PAGE = TypingPage;
})();