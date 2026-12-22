(() => {
  /* ============================================================
     BoardPicker — multi-board chooser (PER_BOARD_PARITY_PLAN.md step 4).
  
     Lists every board the registry OFFERS (`offered`, resolved from
     `offerInUi`) — the same flag the setup wizard reads — whether or not the
     hardware is plugged in right now. It takes the place of the top bar's
     status chip (so it never covers the workspace); with fewer than two offered
     boards, or no roster yet, it renders that chip (`fallback`) unchanged.
  
     Rules:
     - The active board is marked; drivable offered boards can be switched
       to via select_board(slug).
     - Non-drivable boards (protocol not decoded — e.g. the Mini 60 HE Pro
       2.4GHz dongle) are listed but NOT selectable as drive targets, with the
       reason spelled out instead of a mute grey-out.
  
     Exposes window.AetherBoardPicker = { BoardPicker }.
     ============================================================ */
  const {
    useState,
    useEffect,
    useRef
  } = React;
  const I = window.AetherIcons || {};
  const IChevronD = I.IChevronD,
    ICheck = I.ICheck;

  // Why a board can't be driven, in words. `status` comes from the registry.
  const undrivableReason = b => {
    const name = b && b.name || "this board";
    return `${name} can be identified but not driven — its protocol hasn't been ` + `decoded, so Aether has no verified frames to send it.`;
  };

  /* What a board's support rests on, from the registry `status` (levels in docs/BOARD_SUPPORT.md):
     "supported" = tested on the maintainer's keyboard (no label), "reported" = owners ran Aether on it and
     reported it works, anything else that is offered ("bringup") = preview: Aether's code has not been run on it.
     The setup wizard shows the same words. */
  const SUPPORT_LABEL = {
    supported: null,
    reported: "Reported by owners"
  };
  const supportLabel = b => {
    const status = b && b.status || "";
    return status in SUPPORT_LABEL ? SUPPORT_LABEL[status] : "Preview";
  };
  function BoardRow({
    b,
    switching,
    onSelect
  }) {
    const selectable = b.drivable && !b.active && !switching;
    const tag = supportLabel(b);
    const inner = /*#__PURE__*/React.createElement(React.Fragment, null, /*#__PURE__*/React.createElement("span", {
      className: "flex items-center gap-2 min-w-0"
    }, /*#__PURE__*/React.createElement("span", {
      className: `inline-block w-1.5 h-1.5 rounded-full shrink-0
                          ${b.active ? "bg-[var(--good)]" : b.drivable ? "bg-[var(--text-faint)]" : "bg-[var(--warn)]"}`
    }), /*#__PURE__*/React.createElement("span", {
      className: "font-display text-[13px] text-[var(--text)] truncate"
    }, b.name), tag && /*#__PURE__*/React.createElement("span", {
      title: tag === "Preview" ? "Aether has not been run on this board yet" : "Not tested by the maintainer",
      className: "shrink-0 font-mono text-[9px] uppercase tracking-[0.14em] text-[var(--warn)]"
    }, tag)), /*#__PURE__*/React.createElement("span", {
      className: "flex items-center gap-2 ml-auto shrink-0"
    }, /*#__PURE__*/React.createElement("span", {
      className: "font-mono text-[9px] uppercase tracking-[0.14em] text-[var(--text-faint)]"
    }, b.vidPid), b.active && /*#__PURE__*/React.createElement("span", {
      className: "flex items-center gap-1 font-mono text-[9px] uppercase tracking-[0.16em] text-[var(--good)]"
    }, ICheck && /*#__PURE__*/React.createElement(ICheck, {
      size: 10
    }), "Active"), !b.active && b.drivable && /*#__PURE__*/React.createElement("span", {
      className: "font-mono text-[9px] uppercase tracking-[0.16em] text-[var(--accent)]"
    }, switching ? "…" : "Switch"), !b.drivable && /*#__PURE__*/React.createElement("span", {
      className: "font-mono text-[9px] uppercase tracking-[0.16em] text-[var(--warn)]"
    }, "Not drivable")));
    if (selectable) {
      return /*#__PURE__*/React.createElement("button", {
        onClick: () => onSelect(b.slug),
        className: "w-full flex items-center gap-2 px-2.5 h-9 rounded-lg text-left transition-colors hover:bg-white/[0.04]"
      }, inner);
    }
    return /*#__PURE__*/React.createElement("div", {
      className: "w-full"
    }, /*#__PURE__*/React.createElement("div", {
      className: `w-full flex items-center gap-2 px-2.5 h-9 rounded-lg
                       ${b.active ? "bg-[var(--accent)]/10" : ""}`
    }, inner), !b.drivable && /*#__PURE__*/React.createElement("div", {
      className: "px-2.5 pb-2 -mt-0.5 text-[10.5px] leading-relaxed text-[var(--text-dim)]"
    }, undrivableReason(b)));
  }
  function BoardPicker({
    roster,
    active,
    switching,
    onSelect,
    label,
    connected,
    fallback
  }) {
    const [open, setOpen] = useState(false);
    const ref = useRef(null);
    useEffect(() => {
      const h = e => {
        if (ref.current && !ref.current.contains(e.target)) setOpen(false);
      };
      document.addEventListener("mousedown", h);
      return () => document.removeEventListener("mousedown", h);
    }, []);

    // The boards this picker lists = registry entries the registry says may be
    // OFFERED (`offered`, resolved from `offerInUi`) — the SAME flag the wizard
    // reads, so the two pickers can never disagree. It is deliberately NOT a
    // filter on `connected`: an offered board is pickable whether or not it is
    // plugged in right now (select_board() rebinds; connect() then reports
    // honestly if the hardware is absent). Filtering on `connected` was the bug
    // this replaces — the KP-TE153 shares the Win60's VID:PID, so it read as
    // "connected" and appeared here while never being offered at all.
    // `offered` is undefined on older payloads -> fall back to `drivable`.
    const offered = (roster || []).filter(b => b && (b.offered !== undefined ? b.offered : b.drivable));
    // No roster yet (no bridge / plain-browser preview): the plain status chip.
    if (offered.length < 2) return fallback || null;
    const current = active || offered.find(b => b.active) || null;
    const doSelect = slug => {
      setOpen(false);
      onSelect && onSelect(slug);
    };
    return /*#__PURE__*/React.createElement("div", {
      ref: ref,
      className: "relative"
    }, /*#__PURE__*/React.createElement("button", {
      onClick: () => setOpen(o => !o),
      disabled: !!switching,
      title: `${current && current.name || "No board selected"}: choose which of ${offered.length} boards Aether drives`,
      className: `topbar-status${connected ? " linked" : ""} bg-transparent cursor-pointer whitespace-nowrap
                    hover:border-[color-mix(in_srgb,var(--accent)_30%,transparent)] transition-colors
                    disabled:opacity-60`
    }, /*#__PURE__*/React.createElement("span", {
      className: "topbar-dot"
    }), /*#__PURE__*/React.createElement("span", {
      className: "font-title"
    }, switching ? "Switching…" : label), /*#__PURE__*/React.createElement("span", {
      className: "topbar-state"
    }, connected ? "Linked" : "Offline"), IChevronD && /*#__PURE__*/React.createElement(IChevronD, {
      size: 12,
      className: `text-[var(--text-faint)] transition-transform ${open ? "rotate-180" : ""}`
    })), open && /*#__PURE__*/React.createElement("div", {
      className: "absolute top-full right-0 mt-1.5 w-[340px] p-1.5 menu-pop z-[61] animate-[fadeIn_140ms_ease-out]"
    }, /*#__PURE__*/React.createElement("div", {
      className: "px-2.5 pt-1.5 pb-2 font-mono text-[9px] uppercase tracking-[0.22em] text-[var(--text-faint)]"
    }, "Boards"), offered.map(b => /*#__PURE__*/React.createElement(BoardRow, {
      key: b.slug,
      b: b,
      switching: !!switching,
      onSelect: doSelect
    })), /*#__PURE__*/React.createElement("div", {
      className: "h-px bg-[var(--line)] my-1"
    }), /*#__PURE__*/React.createElement("div", {
      className: "px-2.5 py-1.5 text-[10px] leading-relaxed text-[var(--text-faint)]"
    }, "Switching disconnects the current board and rebinds Aether to the one you choose.")));
  }
  window.AetherBoardPicker = {
    BoardPicker,
    supportLabel
  };
})();