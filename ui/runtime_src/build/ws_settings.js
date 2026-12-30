(() => {
  /* ============================================================
     Settings workspace — app configuration & profile management.
     Exports window.AetherWorkspaces.SETTINGS_WIDGETS — an array of widget descriptors:
       { id, title, default:{x,y,w,h}, min:{w,h}, render:(ctx)=>JSX }
     Each render() reads/calls ONLY ctx.* (state + handlers app.jsx passes down).
     ============================================================ */
  const {
    useState,
    useEffect,
    useRef
  } = React;
  const S = window.AetherSections || {};
  const Slider = S.Slider,
    Chip = S.Chip,
    SubTabs = S.SubTabs,
    ToolbarButton = S.ToolbarButton;
  const I = window.AetherIcons || {};
  const ICheck = I.ICheck,
    IPlus = I.IPlus,
    ITrash = I.ITrash,
    IEdit = I.IEdit,
    IDownload = I.IDownload,
    IRefresh = I.IRefresh,
    ISettings = I.ISettings;

  /* ===== Profiles widget ===== */
  function ProfilesWidget(ctx) {
    const {
      profiles = [],
      activeId,
      activeProfileName = "Default",
      switchProfile,
      renameProfile,
      addProfile,
      duplicateProfile,
      deleteProfile
    } = ctx;
    const [editId, setEditId] = useState(null);
    const [editName, setEditName] = useState("");
    const [toast, setToast] = useState(null);
    const flash = msg => {
      setToast(msg);
      setTimeout(() => setToast(null), 2400);
    };
    const handleAdd = () => {
      if (addProfile) {
        addProfile();
        flash("Profile added");
      }
    };
    const handleSwitch = id => {
      if (switchProfile) {
        switchProfile(id);
      }
    };
    const handleStartEdit = (id, name) => {
      setEditId(id);
      setEditName(name);
    };
    const handleSaveEdit = id => {
      if (editName.trim() && renameProfile) {
        renameProfile(id, editName.trim());
        setEditId(null);
        flash(`Renamed to "${editName.trim()}"`);
      }
    };
    const handleDuplicate = id => {
      if (duplicateProfile) {
        duplicateProfile(id);
        flash("Profile duplicated");
      }
    };
    const handleDelete = id => {
      if (deleteProfile && profiles.length > 1) {
        deleteProfile(id);
        flash("Profile deleted");
      }
    };
    return /*#__PURE__*/React.createElement("div", null, /*#__PURE__*/React.createElement("div", {
      className: "mb-4"
    }, /*#__PURE__*/React.createElement("div", {
      className: "font-display text-[11px] uppercase tracking-[0.18em] text-[var(--text-dim)] mb-2"
    }, "Profile Management"), /*#__PURE__*/React.createElement("div", {
      className: "flex items-center justify-between gap-2 mb-3"
    }, /*#__PURE__*/React.createElement("div", {
      className: "text-[13px] text-[var(--text)]"
    }, profiles.length, " profile", profiles.length !== 1 ? "s" : ""), /*#__PURE__*/React.createElement("button", {
      onClick: handleAdd,
      className: "px-2.5 h-8 rounded-md border border-[var(--accent)]/50 bg-[var(--accent)]/15 text-[var(--accent)] font-display text-[10.5px] uppercase tracking-[0.16em] hover:bg-[var(--accent)]/25"
    }, IPlus && /*#__PURE__*/React.createElement("span", {
      className: "inline mr-1"
    }, IPlus && "+"), "Add"))), /*#__PURE__*/React.createElement("div", {
      className: "flex flex-col gap-2 mb-4"
    }, profiles.map(p => {
      const isActive = activeId === p.id;
      const isEditing = editId === p.id;
      return /*#__PURE__*/React.createElement("div", {
        key: p.id,
        className: `rounded-lg border p-3 transition-all ${isActive ? "border-[var(--accent)]/50 bg-[var(--accent)]/[0.06]" : "border-[var(--line)] bg-white/[0.02]"}`
      }, /*#__PURE__*/React.createElement("div", {
        className: "flex items-center justify-between gap-2"
      }, isEditing ? /*#__PURE__*/React.createElement("input", {
        type: "text",
        value: editName,
        onChange: e => setEditName(e.target.value),
        onKeyDown: e => {
          if (e.key === "Enter") handleSaveEdit(p.id);
          if (e.key === "Escape") setEditId(null);
        },
        className: "flex-1 h-7 rounded-md border border-[var(--accent)]/50 bg-[var(--accent)]/10 px-2 text-[12px] text-[var(--text)] font-display outline-none",
        autoFocus: true
      }) : /*#__PURE__*/React.createElement("button", {
        onClick: () => handleSwitch(p.id),
        className: `flex-1 text-left px-2 h-7 rounded-md border transition-all ${isActive ? "border-[var(--accent)]/50 bg-[var(--accent)]/10 text-[var(--accent)]" : "border-transparent bg-white/[0.02] text-[var(--text)] hover:border-[var(--line)]"} font-display text-[12px]`
      }, p.name || "Untitled", isActive && /*#__PURE__*/React.createElement("span", {
        className: "ml-2 text-[10px]"
      }, "\u2713")), /*#__PURE__*/React.createElement("div", {
        className: "flex items-center gap-1"
      }, isEditing ? /*#__PURE__*/React.createElement(React.Fragment, null, /*#__PURE__*/React.createElement("button", {
        onClick: () => handleSaveEdit(p.id),
        className: "w-6 h-6 rounded-md border border-[var(--accent)]/50 bg-[var(--accent)]/15 text-[var(--accent)] flex items-center justify-center text-[11px]"
      }, "\u2713"), /*#__PURE__*/React.createElement("button", {
        onClick: () => setEditId(null),
        className: "w-6 h-6 rounded-md border border-[var(--line)] bg-white/[0.02] text-[var(--text-dim)] flex items-center justify-center text-[11px]"
      }, "\u2715")) : /*#__PURE__*/React.createElement(React.Fragment, null, /*#__PURE__*/React.createElement("button", {
        onClick: () => handleStartEdit(p.id, p.name || "Untitled"),
        className: "w-6 h-6 rounded-md border border-[var(--line)] bg-white/[0.02] text-[var(--text-dim)] hover:border-[color-mix(in_srgb,var(--accent)_30%,transparent)] flex items-center justify-center text-[10px]",
        title: "Rename"
      }, IEdit ? "✎" : "E"), /*#__PURE__*/React.createElement("button", {
        onClick: () => handleDuplicate(p.id),
        className: "w-6 h-6 rounded-md border border-[var(--line)] bg-white/[0.02] text-[var(--text-dim)] hover:border-[color-mix(in_srgb,var(--accent)_30%,transparent)] flex items-center justify-center text-[9px]",
        title: "Duplicate"
      }, "\u25C8"), /*#__PURE__*/React.createElement("button", {
        onClick: () => handleDelete(p.id),
        disabled: profiles.length <= 1,
        className: "w-6 h-6 rounded-md border border-[var(--line)] bg-white/[0.02] text-[var(--text-dim)] hover:border-rose-400/40 hover:text-rose-300 disabled:opacity-40 flex items-center justify-center text-[10px]",
        title: "Delete"
      }, "\u2715")))));
    })), toast && /*#__PURE__*/React.createElement("div", {
      className: "mt-2 text-[11px] font-mono uppercase tracking-[0.16em] text-[var(--accent)]"
    }, "\u2713 ", toast));
  }

  /* ===== Theme widget ===== */
  function ThemeWidget(ctx) {
    const {
      theme = "dark",
      setTheme,
      setThemeOpen
    } = ctx;
    const themes = [{
      id: "dark",
      label: "Dark",
      desc: "Dim background, bright accents"
    }, {
      id: "light",
      label: "Light",
      desc: "Bright background, muted accents"
    }, {
      id: "auto",
      label: "Auto",
      desc: "Match system preference"
    }];
    return /*#__PURE__*/React.createElement("div", null, /*#__PURE__*/React.createElement("div", {
      className: "font-display text-[11px] uppercase tracking-[0.18em] text-[var(--text-dim)] mb-3"
    }, "Appearance"), /*#__PURE__*/React.createElement("div", {
      className: "flex flex-col gap-2 mb-4"
    }, themes.map(t => /*#__PURE__*/React.createElement("button", {
      key: t.id,
      onClick: () => setTheme && setTheme(t.id),
      className: `text-left rounded-lg border p-2.5 transition-all ${theme === t.id ? "border-[var(--accent)]/50 bg-[var(--accent)]/[0.06]" : "border-[var(--line)] bg-white/[0.02] hover:border-[color-mix(in_srgb,var(--accent)_30%,transparent)]"}`
    }, /*#__PURE__*/React.createElement("div", {
      className: "flex items-center justify-between"
    }, /*#__PURE__*/React.createElement("div", null, /*#__PURE__*/React.createElement("div", {
      className: "font-display text-[12px] text-[var(--text)]"
    }, t.label), /*#__PURE__*/React.createElement("div", {
      className: "font-mono text-[10px] text-[var(--text-faint)] mt-0.5"
    }, t.desc)), theme === t.id && /*#__PURE__*/React.createElement("span", {
      className: "text-[var(--accent)]"
    }, "\u2713"))))), /*#__PURE__*/React.createElement("button", {
      onClick: () => setThemeOpen && setThemeOpen(true),
      className: "w-full h-9 rounded-md border border-[var(--accent)]/50 bg-[var(--accent)]/15 text-[var(--accent)] font-display text-[11px] uppercase tracking-[0.16em] hover:bg-[var(--accent)]/25 transition-all"
    }, "Customize Colors"));
  }

  /* ===== System widget: launch behaviour (Windows) =====
     Two independent toggles, both read/written through the bridge:
       Start on launch  → HKCU\...\Run entry (get_autostart / set_autostart)
       Start minimized  → settings.json `startMinimized` (get_tray_prefs /
                          set_start_minimized): the sign-in (autostart) launch
                          begins hidden in the tray with the lighting running;
                          opening Aether yourself always shows the window.
     Without sign-in start it is only a line of text (macOS: what closing the window does). */
  const Toggle = ({
    on,
    onClick,
    label,
    desc
  }) => /*#__PURE__*/React.createElement("div", {
    className: "flex items-center justify-between gap-3 rounded-lg border border-[var(--line)] bg-white/[0.02] p-2.5"
  }, /*#__PURE__*/React.createElement("div", {
    className: "min-w-0"
  }, /*#__PURE__*/React.createElement("div", {
    className: "font-display text-[12px] text-[var(--text)]"
  }, label), /*#__PURE__*/React.createElement("div", {
    className: "font-mono text-[10px] text-[var(--text-faint)] mt-0.5 leading-snug"
  }, desc)), /*#__PURE__*/React.createElement("button", {
    onClick: onClick,
    role: "switch",
    "aria-checked": on,
    "aria-label": label,
    className: `relative w-12 h-6 rounded-full border transition-colors shrink-0
                  ${on ? "bg-[var(--accent)]/30 border-[var(--accent)]/60" : "bg-[rgba(5,11,14,0.5)] border-[var(--line)]"}`
  }, /*#__PURE__*/React.createElement("span", {
    className: `absolute top-0.5 rounded-full transition-all
                        ${on ? "left-[26px] bg-[var(--accent)] shadow-[0_0_10px_var(--accent-glow)]" : "left-0.5 bg-[var(--text-faint)]"}`,
    style: {
      width: 18,
      height: 18
    }
  })));
  function SystemWidget() {
    const [autostart, setAutostart] = useState({
      supported: false,
      enabled: false
    });
    const [tray, setTray] = useState({
      supported: false,
      startMinimized: false
    });
    const [err, setErr] = useState("");

    // The bridge can mount after first paint (WebView2) — poll until it answers
    // once, then stop; both reads are cheap registry/JSON lookups.
    useEffect(() => {
      let cancelled = false,
        done = false;
      const probe = () => {
        const api = window.pywebview?.api;
        if (!api || done) return;
        done = true;
        if (api.get_autostart) api.get_autostart().then(r => {
          if (!cancelled && r && r.ok) setAutostart({
            supported: !!r.supported,
            enabled: !!r.enabled
          });
        }).catch(() => {});
        if (api.get_tray_prefs) api.get_tray_prefs().then(r => {
          if (!cancelled && r && r.ok) setTray({
            supported: !!r.supported,
            startMinimized: !!r.startMinimized
          });
        }).catch(() => {});
      };
      probe();
      const id = setInterval(() => {
        probe();
        if (done) clearInterval(id);
      }, 500);
      return () => {
        cancelled = true;
        clearInterval(id);
      };
    }, []);
    const flip = async (fn, next, apply, revert) => {
      apply(next);
      setErr("");
      const api = window.pywebview?.api;
      if (!api || !api[fn]) return;
      try {
        const r = await api[fn](next);
        if (!(r && r.ok)) {
          revert();
          setErr(r && r.error || "failed");
        }
      } catch (e) {
        revert();
        setErr(String(e));
      }
    };
    const toggleAutostart = () => flip("set_autostart", !autostart.enabled, v => setAutostart(s => ({
      ...s,
      enabled: v
    })), () => setAutostart(s => ({
      ...s,
      enabled: !s.enabled
    })));
    const toggleMinimized = () => flip("set_start_minimized", !tray.startMinimized, v => setTray(s => ({
      ...s,
      startMinimized: v
    })), () => setTray(s => ({
      ...s,
      startMinimized: !s.startMinimized
    })));

    // No start at sign-in here (macOS): "Start minimized" only affects that launch, so neither switch is offered.
    if (!autostart.supported && tray.supported) {
      return /*#__PURE__*/React.createElement("div", {
        className: "font-mono text-[10.5px] text-[var(--text-faint)] leading-relaxed"
      }, "Closing the window keeps Aether running, with your lighting on. Use its menu bar icon to open the window, change the effect or speed, or quit. Starting Aether at sign-in is available on Windows.");
    }
    if (!autostart.supported) {
      return /*#__PURE__*/React.createElement("div", {
        className: "font-mono text-[10.5px] text-[var(--text-faint)] leading-relaxed"
      }, "Launch options (start with the OS, start minimized to the tray) are available on Windows.");
    }
    return /*#__PURE__*/React.createElement("div", null, /*#__PURE__*/React.createElement("div", {
      className: "font-display text-[11px] uppercase tracking-[0.18em] text-[var(--text-dim)] mb-3"
    }, "Launch"), /*#__PURE__*/React.createElement("div", {
      className: "flex flex-col gap-2"
    }, autostart.supported && /*#__PURE__*/React.createElement(Toggle, {
      on: autostart.enabled,
      onClick: toggleAutostart,
      label: "Start on launch",
      desc: "Open Aether automatically when you sign in to Windows."
    }), tray.supported && /*#__PURE__*/React.createElement(Toggle, {
      on: tray.startMinimized,
      onClick: toggleMinimized,
      label: "Start minimized",
      desc: "When Aether starts at sign-in, keep it in the system tray with your lighting running. Opening Aether yourself always shows the window."
    })), err && /*#__PURE__*/React.createElement("div", {
      className: "mt-2 font-mono text-[10px] text-rose-300/90"
    }, err), /*#__PURE__*/React.createElement("div", {
      className: "mt-3 font-mono text-[10px] text-[var(--text-faint)] leading-relaxed"
    }, "Closing the window keeps Aether in the tray; right-click the icon for Open, Hide window, Mini mode and Exit."));
  }

  /* ===== Key statistics widget =====
     Per-key, per-day aggregates (presses, bottom-outs, shallow attempts) from
     the live travel stream, kept on this PC for 90 days. Aggregates only: never
     what you type or when. Bridge: get_stats(1) / set_stats_enabled(bool) /
     clear_stats(). The totals refresh every few seconds while the tab is open. */
  function StatsWidget() {
    const [st, setSt] = useState({
      loaded: false,
      supported: false,
      enabled: false,
      totals: null
    });
    const [err, setErr] = useState("");
    const [confirming, setConfirming] = useState(false);
    const alive = useRef(true);
    const refresh = () => {
      const api = window.pywebview?.api;
      if (!api || !api.get_stats) return;
      api.get_stats(1).then(r => {
        if (!alive.current) return;
        if (r && r.ok) {
          setSt({
            loaded: true,
            supported: !!r.supported,
            enabled: !!r.enabled,
            totals: r.totals || null
          });
        } else {
          setErr(r && r.error || "failed");
        }
      }).catch(() => {});
    };
    useEffect(() => {
      alive.current = true;
      refresh();
      const id = setInterval(refresh, 3000);
      return () => {
        alive.current = false;
        clearInterval(id);
      };
    }, []);
    useEffect(() => {
      if (!confirming) return undefined;
      const id = setTimeout(() => setConfirming(false), 4000);
      return () => clearTimeout(id);
    }, [confirming]);
    const toggle = async () => {
      const next = !st.enabled;
      setSt(s => ({
        ...s,
        enabled: next
      }));
      setErr("");
      const api = window.pywebview?.api;
      if (!api || !api.set_stats_enabled) return;
      try {
        const r = await api.set_stats_enabled(next);
        if (!(r && r.ok)) {
          setSt(s => ({
            ...s,
            enabled: !next
          }));
          setErr(r && r.error || "failed");
        }
      } catch (e) {
        setSt(s => ({
          ...s,
          enabled: !next
        }));
        setErr(String(e));
      }
    };
    const clear = async () => {
      if (!confirming) {
        setConfirming(true);
        return;
      }
      setConfirming(false);
      setErr("");
      const api = window.pywebview?.api;
      if (!api || !api.clear_stats) return;
      try {
        const r = await api.clear_stats();
        if (!(r && r.ok)) setErr(r && r.error || "failed");
      } catch (e) {
        setErr(String(e));
      }
      refresh();
    };
    const t = st.totals || {
      presses: 0,
      bottom: 0,
      shallow: 0
    };
    return /*#__PURE__*/React.createElement("div", null, /*#__PURE__*/React.createElement("div", {
      className: "font-display text-[11px] uppercase tracking-[0.18em] text-[var(--text-dim)] mb-3"
    }, "Privacy"), /*#__PURE__*/React.createElement(Toggle, {
      on: st.enabled,
      onClick: toggle,
      label: "Collect key statistics",
      desc: "Counts presses, bottom-outs and press depth per key, per day, on this PC. Never what you type or when. Kept for 90 days."
    }), st.loaded && !st.supported && /*#__PURE__*/React.createElement("div", {
      className: "mt-2 font-mono text-[10px] text-[var(--text-faint)] leading-relaxed"
    }, "Statistics need a board with a live travel stream (Aula Win60 HE)."), /*#__PURE__*/React.createElement("div", {
      className: "mt-3 font-mono text-[10px] text-[var(--text-faint)] leading-relaxed"
    }, `Today: ${t.presses} presses · ${t.bottom} bottom-outs · ${t.shallow} shallow`), /*#__PURE__*/React.createElement("div", {
      className: "mt-3"
    }, /*#__PURE__*/React.createElement("button", {
      onClick: clear,
      className: confirming ? "px-2.5 h-8 rounded-md border border-rose-400/50 bg-white/[0.02] text-rose-300 font-display text-[10.5px] uppercase tracking-[0.16em]" : "px-2.5 h-8 rounded-md border border-[var(--line)] bg-white/[0.02] text-[var(--text-dim)] font-display text-[10.5px] uppercase tracking-[0.16em] hover:border-rose-400/40 hover:text-rose-300"
    }, confirming ? "Click again to delete all statistics" : "Clear statistics")), err && /*#__PURE__*/React.createElement("div", {
      className: "mt-2 font-mono text-[10px] text-rose-300/90"
    }, err));
  }

  /* ===== Original keyboard state widget =====
     Aether saves the keyboard's own state automatically right before it first
     changes the board (key layers, macros, actuation, colours). This card shows
     that and restores it, or undoes the last restore. Bridge: backup_status() /
     restore_original(true) / undo_restore_original(true); both restores need the
     boolean true. Renders nothing without the bridge or on boards that cannot
     take a snapshot. Only the strings below are ever shown. */
  const origDate = ms => {
    const d = new Date(Number(ms));
    return isNaN(d.getTime()) ? "" : d.toLocaleDateString();
  };
  function OriginalStateWidget() {
    const [st, setSt] = useState(null);
    const [busy, setBusy] = useState(false);
    const [confirm, setConfirm] = useState(""); // "" | "restore" | "undo"
    const [res, setRes] = useState(null);
    const [err, setErr] = useState("");
    const alive = useRef(true);
    const refresh = () => {
      const api = window.pywebview?.api;
      if (!api || !api.backup_status) return;
      api.backup_status().then(r => {
        if (alive.current && r && r.ok) setSt(r);
      }).catch(() => {});
    };
    useEffect(() => {
      alive.current = true;
      refresh();
      const id = setInterval(refresh, 5000);
      return () => {
        alive.current = false;
        clearInterval(id);
      };
    }, []);
    useEffect(() => {
      if (!confirm) return undefined;
      const id = setTimeout(() => setConfirm(""), 4000);
      return () => clearTimeout(id);
    }, [confirm]);
    const run = async kind => {
      if (confirm !== kind) {
        setConfirm(kind);
        return;
      }
      setConfirm("");
      setErr("");
      setRes(null);
      setBusy(true);
      const api = window.pywebview?.api;
      const fn = kind === "restore" ? api?.restore_original : api?.undo_restore_original;
      if (!fn) {
        setBusy(false);
        return;
      }
      try {
        const r = await fn.call(api, true);
        setRes(r || null);
        if (!(r && r.ok) && !(r && Array.isArray(r.failed) && r.failed.length)) {
          setErr(r && r.error || "failed");
        }
      } catch (e) {
        setErr(String(e));
      }
      setBusy(false);
      refresh();
    };
    if (!window.pywebview?.api?.backup_status) return null;
    if (!st || !st.supported) return null;
    const o = st.original;
    const safety = Array.isArray(st.safety) ? st.safety : [];
    const btn = "px-2.5 h-8 rounded-md border bg-white/[0.02] font-display text-[10.5px] uppercase tracking-[0.16em] disabled:opacity-40 disabled:cursor-not-allowed";
    const idle = "border-[var(--line)] text-[var(--text-dim)] hover:border-rose-400/40 hover:text-rose-300";
    const armed = "border-rose-400/50 text-rose-300";
    const failed = res && Array.isArray(res.failed) ? res.failed : [];
    const notCovered = res && Array.isArray(res.notRestorable) ? res.notRestorable : [];
    const restoredN = res && Array.isArray(res.restored) ? res.restored.length : 0;
    const macros = o ? Number(o.macros) || 0 : 0;
    return /*#__PURE__*/React.createElement("div", null, /*#__PURE__*/React.createElement("div", {
      className: "font-display text-[11px] uppercase tracking-[0.18em] text-[var(--text-dim)] mb-3"
    }, "Original keyboard state"), o ? /*#__PURE__*/React.createElement("div", {
      className: "font-mono text-[10px] text-[var(--text-faint)] leading-relaxed"
    }, `Saved ${origDate(o.created)}, ${macros} macro${macros === 1 ? "" : "s"}`) : st.damaged ? /*#__PURE__*/React.createElement("div", {
      className: "font-mono text-[10px] text-rose-300/90 leading-relaxed"
    }, String(st.damaged)) : /*#__PURE__*/React.createElement("div", {
      className: "font-mono text-[10px] text-[var(--text-faint)] leading-relaxed"
    }, "Not saved yet: it is taken automatically right before Aether first changes this keyboard", st.pending ? `. ${String(st.pending)}` : ""), /*#__PURE__*/React.createElement("div", {
      className: "mt-3 flex flex-wrap gap-2"
    }, /*#__PURE__*/React.createElement("button", {
      onClick: () => run("restore"),
      disabled: busy || !st.connected || !o,
      className: `${btn} ${confirm === "restore" ? armed : idle}`
    }, busy ? "Restoring..." : confirm === "restore" ? "Click again to confirm: this rewrites key layers, macros, actuation and colours" : "Restore original state"), safety.length > 0 && /*#__PURE__*/React.createElement("button", {
      onClick: () => run("undo"),
      disabled: busy || !st.connected,
      className: `${btn} ${confirm === "undo" ? armed : idle}`
    }, busy ? "Restoring..." : confirm === "undo" ? "Click again to confirm: this rewrites key layers, macros, actuation and colours" : "Undo last restore")), res && res.ok && /*#__PURE__*/React.createElement("div", {
      className: "mt-2 font-mono text-[10px] text-[var(--text-dim)] leading-relaxed"
    }, `Restored ${restoredN} table${restoredN === 1 ? "" : "s"}`), failed.length > 0 && /*#__PURE__*/React.createElement("div", {
      className: "mt-2 font-mono text-[10px] text-rose-300/90 leading-relaxed"
    }, failed.map((f, i) => /*#__PURE__*/React.createElement("div", {
      key: i
    }, `${String(f && f.table)}: ${String(f && f.reason)}`)), res && res.error && /*#__PURE__*/React.createElement("div", null, String(res.error))), err && /*#__PURE__*/React.createElement("div", {
      className: "mt-2 font-mono text-[10px] text-rose-300/90"
    }, err), notCovered.length > 0 && /*#__PURE__*/React.createElement("div", {
      className: "mt-3 font-mono text-[10px] text-[var(--text-faint)] leading-relaxed"
    }, `Not covered: ${notCovered.map(String).join(", ")}`));
  }

  /* ===== Games widget =====
     Discord-style game detection (games.py). Every 3 s Aether checks which
     programs run, matches them against Discord's public game list (downloaded,
     cached, refreshed weekly) and the programs you added, and switches to the
     mapped profile while a game runs (back again when it closes). Bridge:
     games_status / list_running_games / set_game_profile / add_custom_game /
     refresh_detectable / set_games_auto_switch. Game and program names come
     from outside Aether: they are rendered as plain text only. */
  const agoText = epochS => {
    if (!epochS) return "never";
    const d = Math.max(0, Date.now() / 1000 - epochS);
    if (d < 3600) return "just now";
    if (d < 86400) return `${Math.round(d / 3600)} h ago`;
    return `${Math.round(d / 86400)} days ago`;
  };
  function GamesWidget(ctx) {
    const {
      profiles = [],
      activeId
    } = ctx;
    const [st, setSt] = useState(null);
    const [err, setErr] = useState("");
    const [picker, setPicker] = useState(null); // null = closed, [] = programs
    const [busy, setBusy] = useState("");
    const alive = useRef(true);
    const refresh = () => {
      const api = window.pywebview?.api;
      if (!api || !api.games_status) return;
      api.games_status().then(r => {
        if (!alive.current) return;
        if (r && r.ok) setSt(r);else setErr(r && r.error || "failed");
      }).catch(() => {});
    };
    useEffect(() => {
      alive.current = true;
      refresh();
      const id = setInterval(refresh, 3000);
      return () => {
        alive.current = false;
        clearInterval(id);
      };
    }, []);
    const call = async (fn, ...args) => {
      setErr("");
      const api = window.pywebview?.api;
      if (!api || !api[fn]) return null;
      try {
        const r = await api[fn](...args);
        if (!(r && r.ok)) setErr(r && r.error || "failed");
        refresh();
        return r;
      } catch (e) {
        setErr(String(e));
        return null;
      }
    };
    const openPicker = async () => {
      setBusy("scan");
      const r = await call("list_running_games");
      setBusy("");
      setPicker(r && r.ok ? r.programs || [] : null);
    };
    const pick = async prog => {
      let id = prog.gameId;
      if (!id) {
        const r = await call("add_custom_game", prog.exe, prog.name);
        if (!(r && r.ok)) return;
        id = r.id;
      }
      await call("set_game_profile", id, activeId || profiles[0] && profiles[0].id || null);
      setPicker(null);
    };
    const refreshList = async () => {
      setBusy("list");
      await call("refresh_detectable");
      setBusy("");
    };
    const profName = id => (profiles.find(p => p.id === id) || {}).name || "missing profile";
    const head = /*#__PURE__*/React.createElement("div", {
      className: "font-display text-[11px] uppercase tracking-[0.18em] text-[var(--text-dim)] mb-3"
    }, "Games");
    if (!st) return /*#__PURE__*/React.createElement("div", null, head, /*#__PURE__*/React.createElement("div", {
      className: "font-mono text-[10.5px] text-[var(--text-faint)]"
    }, "Loading\u2026"));
    if (!st.available) {
      return /*#__PURE__*/React.createElement("div", null, head, /*#__PURE__*/React.createElement("div", {
        className: "font-mono text-[10.5px] text-[var(--text-faint)] leading-relaxed"
      }, "Game detection (switch profiles when a game starts) is available on Windows."));
    }
    const detected = st.detected || [];
    const now = detected.find(d => d.id === st.foreground) || detected[0] || null;
    const games = st.games || [];
    const dl = st.detectable || {};
    const btn = "px-2.5 h-8 rounded-md border border-[var(--line)] bg-white/[0.02] text-[var(--text-dim)] font-display text-[10.5px] uppercase tracking-[0.16em] hover:border-[color-mix(in_srgb,var(--accent)_30%,transparent)] disabled:opacity-50";
    return /*#__PURE__*/React.createElement("div", null, head, /*#__PURE__*/React.createElement(Toggle, {
      on: !!st.autoSwitch,
      onClick: () => call("set_games_auto_switch", !st.autoSwitch),
      label: "Auto-switch profiles for games",
      desc: "When a mapped game starts or comes to the front, switch to its profile and apply it to the keyboard (actuation and rapid trigger on all keys, SOCD, lighting). Switches back when the game closes."
    }), /*#__PURE__*/React.createElement("div", {
      className: "mt-3 flex items-center gap-2 font-mono text-[10.5px] text-[var(--text-dim)]",
      "data-games-now": true
    }, /*#__PURE__*/React.createElement("span", {
      className: `w-2 h-2 rounded-full shrink-0 ${now ? "bg-[var(--accent)] shadow-[0_0_8px_var(--accent-glow)]" : "bg-[var(--text-faint)]"}`
    }), /*#__PURE__*/React.createElement("span", {
      className: "truncate"
    }, now ? `Now playing: ${now.name}` : "No game detected"), st.active && /*#__PURE__*/React.createElement("span", {
      className: "text-[var(--accent)] truncate"
    }, `→ ${profName(st.active.profileId)}`)), /*#__PURE__*/React.createElement("div", {
      className: "mt-3 flex flex-col gap-1.5"
    }, games.length === 0 && /*#__PURE__*/React.createElement("div", {
      className: "font-mono text-[10px] text-[var(--text-faint)] leading-relaxed"
    }, "No games mapped yet. Start a game, then add it from the running programs."), games.map(g => /*#__PURE__*/React.createElement("div", {
      key: g.id,
      className: "flex items-center gap-2 rounded-lg border border-[var(--line)] bg-white/[0.02] px-2.5 py-1.5"
    }, /*#__PURE__*/React.createElement("span", {
      className: "flex-1 min-w-0 truncate font-display text-[12px] text-[var(--text)]",
      title: g.name
    }, g.name), /*#__PURE__*/React.createElement("select", {
      value: g.profileId || "",
      "aria-label": `Profile for ${g.name}`,
      onChange: e => e.target.value && call("set_game_profile", g.id, e.target.value),
      className: "h-7 max-w-[140px] rounded-md border border-[var(--line)] bg-[rgba(5,11,14,0.5)] px-1.5 text-[11px] text-[var(--text)] font-display outline-none"
    }, !g.profileId && /*#__PURE__*/React.createElement("option", {
      value: ""
    }, "Choose profile"), profiles.map(p => /*#__PURE__*/React.createElement("option", {
      key: p.id,
      value: p.id
    }, p.name || "Untitled"))), /*#__PURE__*/React.createElement("button", {
      onClick: () => call("set_game_profile", g.id, null),
      title: "Remove",
      className: "w-6 h-6 rounded-md border border-[var(--line)] bg-white/[0.02] text-[var(--text-dim)] hover:border-rose-400/40 hover:text-rose-300 flex items-center justify-center text-[10px]"
    }, "\u2715")))), /*#__PURE__*/React.createElement("div", {
      className: "mt-3 flex gap-2"
    }, /*#__PURE__*/React.createElement("button", {
      onClick: openPicker,
      disabled: busy === "scan",
      className: btn
    }, busy === "scan" ? "Scanning…" : "Add running program"), picker && /*#__PURE__*/React.createElement("button", {
      onClick: () => setPicker(null),
      className: btn
    }, "Cancel")), picker && /*#__PURE__*/React.createElement("div", {
      className: "mt-2 max-h-[180px] overflow-auto flex flex-col gap-1 rounded-lg border border-[var(--line)] p-1.5",
      "data-games-picker": true
    }, picker.length === 0 && /*#__PURE__*/React.createElement("div", {
      className: "font-mono text-[10px] text-[var(--text-faint)] p-1"
    }, "No programs found."), picker.slice(0, 60).map(p => /*#__PURE__*/React.createElement("button", {
      key: p.exe,
      onClick: () => pick(p),
      className: "text-left rounded-md px-2 py-1 hover:bg-[var(--accent)]/10 border border-transparent hover:border-[var(--accent)]/30"
    }, /*#__PURE__*/React.createElement("div", {
      className: "font-display text-[11.5px] text-[var(--text)] truncate"
    }, p.name, p.gameId && /*#__PURE__*/React.createElement("span", {
      className: "ml-2 text-[9.5px] text-[var(--accent)] uppercase tracking-[0.14em]"
    }, "game")), /*#__PURE__*/React.createElement("div", {
      className: "font-mono text-[9.5px] text-[var(--text-faint)] truncate"
    }, p.exe)))), /*#__PURE__*/React.createElement("div", {
      className: "mt-3 flex items-center justify-between gap-2 font-mono text-[10px] text-[var(--text-faint)]"
    }, /*#__PURE__*/React.createElement("span", {
      className: "truncate"
    }, `Discord game list: ${(dl.count || 0).toLocaleString()} games · updated ${agoText(dl.fetched)}`), /*#__PURE__*/React.createElement("button", {
      onClick: refreshList,
      disabled: busy === "list",
      className: btn
    }, busy === "list" ? "Updating…" : "Update")), dl.error && /*#__PURE__*/React.createElement("div", {
      className: "mt-1 font-mono text-[10px] text-rose-300/90"
    }, dl.error), err && /*#__PURE__*/React.createElement("div", {
      className: "mt-2 font-mono text-[10px] text-rose-300/90"
    }, err), /*#__PURE__*/React.createElement("div", {
      className: "mt-3 font-mono text-[10px] text-[var(--text-faint)] leading-relaxed"
    }, "Program names are checked on this PC only and never stored or sent. The game list is downloaded from Discord; nothing is uploaded."));
  }

  /* ===== Backup/Import widget ===== */
  function BackupWidget(ctx) {
    const {
      applyState,
      collectState,
      profiles
    } = ctx;
    const [message, setMessage] = useState("");
    const handleExport = () => {
      try {
        // Capture the REAL current configuration. collectState() is the exact
        // flat shape applyState() consumes on import, so export->import round-
        // trips; profiles is included so the whole saved set travels with it.
        const live = typeof collectState === "function" && collectState() || {};
        const state = {
          timestamp: new Date().toISOString(),
          app: "AetherHE",
          profiles: Array.isArray(profiles) ? profiles : [],
          ...live
        };
        const json = JSON.stringify(state, null, 2);
        const blob = new Blob([json], {
          type: "application/json"
        });
        const url = URL.createObjectURL(blob);
        const link = document.createElement("a");
        link.href = url;
        link.download = `aether-backup-${Date.now()}.json`;
        link.click();
        URL.revokeObjectURL(url);
        setMessage("Settings exported");
        setTimeout(() => setMessage(""), 2400);
      } catch (e) {
        setMessage("Export failed");
        setTimeout(() => setMessage(""), 2400);
      }
    };
    const handleImport = async () => {
      const input = document.createElement("input");
      input.type = "file";
      input.accept = "application/json";
      input.onchange = async e => {
        const file = e.target.files?.[0];
        if (!file) return;
        try {
          const text = await file.text();
          const data = JSON.parse(text);
          if (applyState && typeof applyState === "function") {
            applyState(data);
            setMessage("Settings imported");
            setTimeout(() => setMessage(""), 2400);
          }
        } catch (err) {
          setMessage("Import failed");
          setTimeout(() => setMessage(""), 2400);
        }
      };
      input.click();
    };
    return /*#__PURE__*/React.createElement("div", null, /*#__PURE__*/React.createElement("div", {
      className: "font-display text-[11px] uppercase tracking-[0.18em] text-[var(--text-dim)] mb-3"
    }, "Settings"), /*#__PURE__*/React.createElement("p", {
      className: "text-[11.5px] text-[var(--text-faint)] leading-relaxed mb-4"
    }, "Export or import your configuration. Backups include profiles, keymaps, lighting effects, and all settings."), /*#__PURE__*/React.createElement("div", {
      className: "flex flex-col gap-2"
    }, /*#__PURE__*/React.createElement("button", {
      onClick: handleExport,
      className: "h-9 rounded-md border border-[var(--accent)]/50 bg-[var(--accent)]/15 text-[var(--accent)] font-display text-[11px] uppercase tracking-[0.16em] hover:bg-[var(--accent)]/25 transition-all"
    }, IDownload ? "↓" : "Export", " Export"), /*#__PURE__*/React.createElement("button", {
      onClick: handleImport,
      className: "h-9 rounded-md border border-[var(--accent)]/50 bg-[var(--accent)]/15 text-[var(--accent)] font-display text-[11px] uppercase tracking-[0.16em] hover:bg-[var(--accent)]/25 transition-all"
    }, IDownload ? "↑" : "Import", " Import")), message && /*#__PURE__*/React.createElement("div", {
      className: "mt-3 text-[11px] font-mono uppercase tracking-[0.16em] text-[var(--accent)]"
    }, "\u2713 ", message));
  }

  /* ===== About/Update widget ===== */
  function AboutWidget(ctx) {
    const {
      setWizardOpen,
      setSubmitOpen
    } = ctx;
    const [version, setVersion] = useState("—");
    // `info` holds the check_update() result — apply_update REQUIRES the asset
    // url/name from it (Api.apply_update(asset_url, asset_name)); calling it bare
    // raises a missing-argument TypeError.
    const [updateState, setUpdateState] = useState({
      phase: "idle",
      msg: "",
      info: null
    });
    useEffect(() => {
      const api = window.pywebview?.api;
      if (!api?.app_version) return;
      api.app_version().then(r => {
        if (r?.ok) setVersion(r.version);
      }).catch(() => {});
    }, []);
    const checkUpdate = async () => {
      const api = window.pywebview?.api;
      if (!api?.check_update) return;
      setUpdateState({
        phase: "checking",
        msg: "Checking for updates…",
        info: null
      });
      try {
        const r = await api.check_update();
        if (!r?.ok) {
          // Surface the real reason (rate limit, offline, DNS) instead of a bare
          // "Check failed" — this is the only place the user can see it.
          setUpdateState({
            phase: "error",
            msg: `Check failed: ${r?.error || "unknown error"}`,
            info: null
          });
          return;
        }
        // updater.check_for_update() returns `update` / `latest` / `asset_url`.
        // (It has never returned `available` or `version`: reading those meant
        // this button reported "You're up to date" even when a release existed.)
        if (r.update) {
          setUpdateState({
            phase: "available",
            msg: `Update available: v${r.latest}`,
            info: r
          });
        } else if (r.newer) {
          // Newer release exists but ships no asset this OS can install.
          setUpdateState({
            phase: "uptodate",
            msg: `v${r.latest} available, but no installer for this platform`,
            info: null
          });
        } else {
          setUpdateState({
            phase: "uptodate",
            msg: "You're up to date",
            info: null
          });
        }
      } catch (e) {
        setUpdateState({
          phase: "error",
          msg: `Check failed: ${e}`,
          info: null
        });
      }
    };
    const applyUpdate = async () => {
      const api = window.pywebview?.api;
      const info = updateState.info;
      if (!api?.apply_update || !info?.asset_url) return;
      setUpdateState(s => ({
        ...s,
        phase: "installing",
        msg: "Downloading…"
      }));
      // The installer is ~20 MB; poll so the window isn't silently frozen. The
      // timer is cleared in every exit path below (including the throw).
      let poll = null;
      if (api.update_progress) {
        poll = setInterval(async () => {
          try {
            const p = await api.update_progress();
            if (!p?.ok) return;
            if (p.phase === "downloading" && p.total) {
              const mb = n => (n / 1048576).toFixed(1);
              setUpdateState(s => s.phase === "installing" ? {
                ...s,
                msg: `Downloading… ${p.pct}%  (${mb(p.done)} / ${mb(p.total)} MB)`
              } : s);
            } else if (p.phase === "verified") {
              setUpdateState(s => s.phase === "installing" ? {
                ...s,
                msg: "Verifying download…"
              } : s);
            } else if (p.phase === "installing") {
              setUpdateState(s => s.phase === "installing" ? {
                ...s,
                msg: "Installing…"
              } : s);
            }
          } catch {}
        }, 400);
      }
      const stop = () => {
        if (poll) {
          clearInterval(poll);
          poll = null;
        }
      };
      try {
        // Last argument: a click, not the launch-time flow (macOS retries an
        // in-place install that failed before only when the user asks).
        const r = await api.apply_update(info.asset_url, info.asset_name, info.asset_size, info.asset_sha256, true);
        stop();
        if (!r?.ok) {
          setUpdateState(s => ({
            ...s,
            phase: "error",
            msg: `Installation failed: ${r?.error || "unknown error"}`
          }));
          return;
        }
        // Windows launches the installer and the app must quit; Flatpak installs
        // in place and needs a manual restart. Say which one happened.
        const msg = r.quit ? "Installer launched — Aether will close and reopen." : r.restart ? "Update installed — quit and reopen Aether to apply it." : S.updateDownloadedText(r, "Update complete");
        setUpdateState(s => ({
          ...s,
          phase: "installed",
          msg
        }));
      } catch (e) {
        stop();
        setUpdateState(s => ({
          ...s,
          phase: "error",
          msg: `Installation failed: ${e}`
        }));
      }
    };
    const openWizard = () => {
      if (setWizardOpen) setWizardOpen(true);
    };
    return /*#__PURE__*/React.createElement("div", null, /*#__PURE__*/React.createElement("div", {
      className: "font-display text-[11px] uppercase tracking-[0.18em] text-[var(--text-dim)] mb-3"
    }, "About"), /*#__PURE__*/React.createElement("div", {
      className: "rounded-lg border border-[var(--line)] bg-white/[0.02] p-3 mb-4"
    }, /*#__PURE__*/React.createElement("div", {
      className: "flex items-baseline justify-between mb-2"
    }, /*#__PURE__*/React.createElement("span", {
      className: "font-mono text-[10px] uppercase tracking-[0.18em] text-[var(--text-faint)]"
    }, "Version"), /*#__PURE__*/React.createElement("span", {
      className: "font-display text-[13px] text-[var(--text)]"
    }, version)), /*#__PURE__*/React.createElement("div", {
      className: "font-mono text-[9px] text-[var(--text-faint)]"
    }, "AetherHE Desktop Controller")), /*#__PURE__*/React.createElement("div", {
      className: "flex flex-col gap-2 mb-4"
    }, /*#__PURE__*/React.createElement("button", {
      onClick: checkUpdate,
      disabled: updateState.phase === "checking",
      className: "h-9 rounded-md border border-[var(--accent)]/50 bg-[var(--accent)]/15 text-[var(--accent)] font-display text-[11px] uppercase tracking-[0.16em] hover:bg-[var(--accent)]/25 disabled:opacity-50 transition-all"
    }, IRefresh ? "↻" : "Check", " Check for Updates"), (updateState.phase === "available" || updateState.phase === "installing") && /*#__PURE__*/React.createElement("button", {
      onClick: applyUpdate,
      disabled: updateState.phase === "installing",
      className: "h-9 rounded-md border border-[var(--accent)] bg-[var(--accent)]/15 text-[var(--accent)] font-display text-[11px] uppercase tracking-[0.16em] hover:bg-[var(--accent)]/25 disabled:opacity-50 transition-all"
    }, updateState.phase === "installing" ? "Installing…" : "Install Update"), /*#__PURE__*/React.createElement("button", {
      onClick: openWizard,
      className: "h-9 rounded-md border border-[var(--line)] bg-white/[0.02] text-[var(--text-dim)] font-display text-[11px] uppercase tracking-[0.16em] hover:border-[color-mix(in_srgb,var(--accent)_30%,transparent)] transition-all"
    }, "Setup Wizard"), /*#__PURE__*/React.createElement("button", {
      className: "btn",
      onClick: () => setSubmitOpen && setSubmitOpen(true)
    }, "Submit a board")), updateState.msg && /*#__PURE__*/React.createElement("div", {
      className: `text-[11px] font-mono uppercase tracking-[0.16em] ${updateState.phase === "error" ? "text-rose-300" : "text-[var(--text-faint)]"}`
    }, updateState.msg));
  }

  /* ===== Widget array export ===== */
  const SETTINGS_WIDGETS = [{
    id: "profiles",
    title: "Profiles",
    default: {
      x: 40,
      y: 32,
      w: 380,
      h: 380
    },
    min: {
      w: 300,
      h: 280
    },
    render: ProfilesWidget
  }, {
    id: "theme",
    title: "Theme",
    default: {
      x: 440,
      y: 32,
      w: 340,
      h: 280
    },
    min: {
      w: 280,
      h: 220
    },
    render: ThemeWidget
  }, {
    id: "backup",
    title: "Backup",
    default: {
      x: 40,
      y: 432,
      w: 380,
      h: 240
    },
    min: {
      w: 300,
      h: 180
    },
    render: BackupWidget
  }, {
    id: "about",
    title: "About/Update",
    default: {
      x: 440,
      y: 432,
      w: 340,
      h: 320
    },
    min: {
      w: 280,
      h: 240
    },
    render: AboutWidget
  }, {
    id: "system",
    title: "System",
    default: {
      x: 800,
      y: 32,
      w: 360,
      h: 300
    },
    min: {
      w: 300,
      h: 220
    },
    render: SystemWidget
  }, {
    id: "stats",
    title: "Key statistics",
    default: {
      x: 800,
      y: 352,
      w: 360,
      h: 260
    },
    min: {
      w: 300,
      h: 200
    },
    render: StatsWidget
  }, {
    id: "original",
    title: "Original keyboard state",
    default: {
      x: 40,
      y: 692,
      w: 380,
      h: 280
    },
    min: {
      w: 300,
      h: 200
    },
    render: OriginalStateWidget
  }, {
    id: "games",
    title: "Games",
    default: {
      x: 800,
      y: 632,
      w: 360,
      h: 460
    },
    min: {
      w: 320,
      h: 300
    },
    render: GamesWidget
  }];
  window.AetherWorkspaces = window.AetherWorkspaces || {};
  window.AetherWorkspaces.SETTINGS_WIDGETS = SETTINGS_WIDGETS;
})();