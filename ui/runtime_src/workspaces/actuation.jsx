(() => {
/* ============================================================
   Actuation workspace — the REFERENCE workspace for the desktop-widget shell.
   Exports window.AetherWorkspaces.ACTUATION_WIDGETS — an array of widget descriptors:
     { id, title, default:{x,y,w,h}, min:{w,h}, render:(ctx)=>JSX }
   Each render() reads/calls ONLY ctx.* (state + handlers app.jsx passes down).
   Control JSX + telemetry (SwitchRender depth math, live depth) reused verbatim
   from the old ActuationSection via window.AetherSections shared primitives.
   ============================================================ */
const { useState, useMemo } = React;
const S = window.AetherSections || {};
const Slider = S.Slider, Chip = S.Chip, SwitchRender = S.SwitchRender;
const I = window.AetherIcons || {};
const ICheck = I.ICheck, ICrosshair = I.ICrosshair;

/* Shared apply-button class + confirm toast (from ActuationSection). */
const applyBtnCls = (enabled) =>
  `px-4 h-9 rounded-md border font-display text-[12px] uppercase tracking-[0.16em] transition-all ${
    enabled
      ? "border-[var(--accent)] bg-[var(--accent)] text-[var(--accent-fg)] shadow-[0_0_18px_var(--accent-glow)] hover:brightness-110"
      : "border-[var(--line)] bg-white/[0.02] text-[var(--text-faint)] cursor-not-allowed"
  }`;
const useFlash = () => {
  const [confirm, setConfirm] = useState(null);
  const flash = (msg) => { setConfirm(msg); setTimeout(() => setConfirm(null), 2400); };
  return [confirm, flash];
};
const ConfirmToast = ({ confirm }) => confirm ? (
  <span className="font-mono text-[11px] uppercase tracking-[0.16em] text-[var(--accent)]">✓ {confirm}</span>
) : null;

/* ============================================================
   Board-awareness helpers (additive — PER_BOARD_PARITY_PLAN step 6).
   ctx.board is the board-context value from components/board-context.jsx
   (locked contract). Everything falls back to today's hardcoded values when
   the board declares nothing, so the Win60 (and any unknown board) renders
   exactly as before.
   ============================================================ */
const boardCtxOf = (ctx) =>
  (ctx && ctx.board)
  || (window.AetherBoard && window.AetherBoard.UNKNOWN_BOARD)
  || { board: null, lighting: null, actuation: null,
       cap: () => undefined, capState: () => "unknown", isSupported: () => true };

/* [min, max] from a registry range with a hardcoded fallback (today's values). */
const rangeOr = (r, fallback) =>
  (Array.isArray(r) && r.length === 2 && isFinite(r[0]) && isFinite(r[1])) ? r : fallback;

/* ===== Travel widget (actuation point + rapid trigger + live switch render) ===== */
function TravelWidget(ctx) {
  const {
    actuation, setActuation, rtPress, setRtPress, rtRelease, setRtRelease,
    rtEnabled, setRtEnabled, travelTest, setTravelTest, liveMax = 0,
    selectedKeys, applyActuation,
  } = ctx;
  const selectedCount = selectedKeys ? selectedKeys.size : 0;
  const scope = selectedCount > 0 ? `${selectedCount} selected key${selectedCount > 1 ? "s" : ""}` : "no keys (select some)";
  const canApply = selectedCount > 0;
  const [confirm, flash] = useFlash();

  /* Board awareness (additive): ranges from the registry actuation block when
     present (the Win60's block equals today's hardcoded values), rapid-trigger
     gated on the capability flag ("wip" = source-only = unavailable; unknown =
     fail-open = render as today). */
  const bctx = boardCtxOf(ctx);
  const bact = bctx.actuation;
  const boardName = (bctx.board && bctx.board.name) || "this board";
  const [travelMin, travelMax] = rangeOr(bact && bact.travelRange, [0.1, 3.4]);
  const [rtMin, rtMax] = rangeOr(bact && bact.rtRange, [0.05, 2.0]);
  const rtState = bctx.capState ? bctx.capState("rapidTrigger") : "unknown";
  const rtAvailable = rtState === "yes" || rtState === "unknown";
  const [busy, setBusy] = useState(false);
  const handleApplyTravel = async () => {
    if (!canApply || !applyActuation || busy) return;
    const rt = (rtEnabled && rtAvailable) ? ` · RT press ${rtPress.toFixed(2)}mm / release ${rtRelease.toFixed(2)}mm` : "";
    const n = selectedCount, mm = actuation;
    setBusy(true);
    try {
      const r = await applyActuation();
      // Confirm only a write the board read back (failures surface as a notice).
      if (r && r.ok && r.confirmed) flash(`Wrote ${mm.toFixed(2)}mm to ${n} key${n === 1 ? "" : "s"}${rt}`);
    } finally { setBusy(false); }
  };
  return (
    <div className="grid grid-cols-1 lg:grid-cols-[280px_1fr] gap-5">
      {/* Live switch render */}
      <div className="glass p-4">
        <div className="flex items-center justify-between mb-3">
          <span className="font-display text-[11px] uppercase tracking-[0.18em] text-[var(--text-dim)]">Travel Test</span>
          <button onClick={() => setTravelTest(!travelTest)}
            className={`relative w-10 h-5 rounded-full border transition-colors
                        ${travelTest ? "bg-[var(--accent)]/30 border-[var(--accent)]/60" : "bg-white/[0.04] border-[var(--line)]"}`}>
            <span className={`absolute top-0.5 w-3.5 h-3.5 rounded-full transition-all
                              ${travelTest ? "left-[20px] bg-[var(--accent)] shadow-[0_0_10px_var(--accent-glow)]" : "left-0.5 bg-slate-400"}`}/>
          </button>
        </div>
        <SwitchRender depth={travelTest ? liveMax : actuation} actuation={actuation}/>
      </div>
      {/* Controls */}
      <div>
        <p className="text-[12px] text-[var(--text-dim)] mb-3">
          Select keys on the board, set the actuation point, then press <span className="text-[var(--accent)]">Apply</span> — only the selected keys are written. Nothing is sent while you move the slider.
        </p>
        <div className="mb-5 inline-flex items-center gap-2 px-3 h-7 rounded-md border border-[var(--accent)]/30 bg-[var(--accent)]/[0.06]">
          <span className="font-mono text-[10px] uppercase tracking-[0.18em] text-[var(--text-dim)]">Applying to</span>
          <span className="font-display text-[11px] uppercase tracking-[0.16em] text-[var(--accent)]">{scope}</span>
        </div>
        <div className="mb-5">
          <Slider label="Key Trigger Travel" value={actuation} min={travelMin} max={travelMax} step={0.05} unit="mm" onChange={setActuation}/>
          <div className="flex items-center gap-2 mt-2">
            <button onClick={() => setActuation(Math.max(travelMin, actuation - 0.05))}
              className="w-7 h-7 rounded-md border border-[var(--line)] bg-white/[0.02] text-[var(--text-dim)] hover:border-[color-mix(in_srgb,var(--accent)_30%,transparent)]">−</button>
            <div className="px-3 h-7 rounded-md border border-[var(--line)] bg-white/[0.02] grid place-items-center font-mono text-[12px] text-[var(--text)]">
              {actuation.toFixed(2)} mm
            </div>
            <button onClick={() => setActuation(Math.min(travelMax, actuation + 0.05))}
              className="w-7 h-7 rounded-md border border-[var(--line)] bg-white/[0.02] text-[var(--text-dim)] hover:border-[color-mix(in_srgb,var(--accent)_30%,transparent)]">+</button>
          </div>
        </div>
        {rtAvailable ? (
          <>
            <label className="flex items-center gap-2 cursor-pointer select-none mb-3">
              <span className={`w-4 h-4 rounded border grid place-items-center transition
                                ${rtEnabled ? "border-[var(--accent)] bg-[var(--accent)]/20" : "border-[var(--line)] bg-white/[0.02]"}`}
                    onClick={() => setRtEnabled(!rtEnabled)}>
                {rtEnabled && ICheck && <ICheck size={10} className="text-[var(--accent)]"/>}
              </span>
              <input type="checkbox" checked={rtEnabled} onChange={(e) => setRtEnabled(e.target.checked)} className="sr-only"/>
              <span className="font-display text-[11.5px] uppercase tracking-[0.16em] text-[var(--text)]">Rapid Trigger</span>
              {Chip && <Chip color="accent">RT</Chip>}
            </label>
            <p className="text-[11.5px] text-[var(--text-faint)] leading-relaxed mb-4">
              Rapid Trigger dynamically actuates and resets your key based on your intent — perfect for counter-strafing and rebound presses.
            </p>
            {rtEnabled && (
              <div className="grid grid-cols-2 gap-5 mt-4 p-4 rounded-lg border border-[var(--accent)]/20 bg-[var(--accent)]/[0.05]">
                <Slider label="Press Sensitivity" value={rtPress} min={rtMin} max={rtMax} step={0.05} unit="mm" onChange={setRtPress}/>
                <Slider label="Release Sensitivity" value={rtRelease} min={rtMin} max={rtMax} step={0.05} unit="mm" onChange={setRtRelease}/>
              </div>
            )}
          </>
        ) : (
          /* Unavailable — same info-box idiom as Dead Band / Switch / Calibration
             (and the pre-existing Polling readout): bordered ink card, mono body. */
          <div className="mb-4 p-4 rounded-lg border border-[var(--line)] bg-[rgba(5,11,14,0.5)]">
            <div className="flex items-center gap-2 mb-1.5">
              <span className="font-display text-[11.5px] uppercase tracking-[0.16em] text-[var(--text-dim)]">Rapid Trigger</span>
              {Chip && <Chip color="accent">RT</Chip>}
            </div>
            <p className="font-mono text-[11px] text-[var(--text-dim)] leading-relaxed">
              {rtState === "wip"
                ? `Rapid trigger is not yet available on ${boardName} — its protocol is known only from vendor driver source and has not been verified on hardware, so Aether will not drive it.`
                : `${boardName} does not support rapid trigger.`}
            </p>
          </div>
        )}
        <div className="mt-6 flex items-center gap-3">
          <button onClick={handleApplyTravel} disabled={!canApply || busy} className={applyBtnCls(canApply && !busy)}>
            {busy ? "Writing…" : <>Apply to {selectedCount || 0} key{selectedCount === 1 ? "" : "s"}</>}
          </button>
          {confirm ? <ConfirmToast confirm={confirm}/>
            : <span className="font-mono text-[10.5px] uppercase tracking-[0.18em] text-[var(--text-faint)]">
                {canApply ? "writes only the selected keys" : "select keys on the board to enable"}
              </span>}
        </div>
      </div>
    </div>
  );
}

/* ===== Dead Band widget ===== */
function DeadBandWidget(ctx) {
  const { deadTop, setDeadTop, deadBottom, setDeadBottom, selectedKeys, applyDeadband } = ctx;
  const selectedCount = selectedKeys ? selectedKeys.size : 0;
  const [confirm, flash] = useFlash();

  /* Board awareness (additive). deadzoneScope "global" means the dead zones
     live in ONE whole-board config table — a per-key control CANNOT work on
     that hardware, so the widget becomes a single board-wide control. The
     Win60 declares "per-key" (and unknown boards declare nothing), so both
     take the original per-key path unchanged. */
  const bctx = boardCtxOf(ctx);
  const bact = bctx.actuation;
  const boardName = (bctx.board && bctx.board.name) || "this board";
  const globalScope = !!(bact && bact.deadzoneScope === "global");
  const [dzMin, dzMax] = rangeOr(bact && bact.deadzoneRange, [0.0, 0.5]);
  const dzState = bctx.capState ? bctx.capState("deadzone") : "unknown";
  const canApply = globalScope ? true : selectedCount > 0;

  const handleApplyDead = async () => {
    if (!canApply || !applyDeadband) return;
    const msg = `Wrote dead band ${(deadTop ?? 0.04).toFixed(2)}/${(deadBottom ?? 0.05).toFixed(2)}mm to ${globalScope ? "the whole board" : `${selectedCount} key${selectedCount === 1 ? "" : "s"}`}`;
    const r = await applyDeadband();
    if (r && r.ok) flash(msg);     // failures surface as a notice instead
  };

  /* Capability gate: "wip" = decoded from vendor source only, never proven on
     hardware — do not drive it. The Win60 flag is a hard true (and unknown
     boards fail open), so this branch never renders there. */
  if (dzState === "wip" || dzState === "no") {
    return (
      <div>
        <p className="text-[12px] text-[var(--text-dim)] mb-4">
          Configure the dead-band region near the keycap's rest and bottom-out positions — noise inside this band is ignored.
        </p>
        <div className="p-4 rounded-lg border border-[var(--line)] bg-[rgba(5,11,14,0.5)] font-mono text-[11px] text-[var(--text-dim)] leading-relaxed">
          {dzState === "wip"
            ? `Dead-band control is not yet available on ${boardName} — its protocol is known only from vendor driver source and has not been verified on hardware, so Aether will not drive it.`
            : `${boardName} does not support dead-band configuration.`}
        </div>
      </div>
    );
  }

  return (
    <div>
      <p className="text-[12px] text-[var(--text-dim)] mb-5">
        {globalScope ? (
          <>Configure the dead-band region near the keycap's rest and bottom-out positions — noise inside this band is ignored. On {boardName} the dead zones are a <span className="text-[var(--accent)]">single board-wide setting</span>: per-key dead bands are not possible on this hardware, so these values apply to every key at once.</>
        ) : (
          <>Configure the dead-band region near the keycap's rest and bottom-out positions — noise inside this band is ignored. Press <span className="text-[var(--accent)]">Apply</span> to write to the selected keys.</>
        )}
      </p>
      {globalScope && (
        <div className="mb-5 inline-flex items-center gap-2 px-3 h-7 rounded-md border border-[var(--accent)]/30 bg-[var(--accent)]/[0.06]">
          <span className="font-mono text-[10px] uppercase tracking-[0.18em] text-[var(--text-dim)]">Scope</span>
          <span className="font-display text-[11px] uppercase tracking-[0.16em] text-[var(--accent)]">Whole board · every key</span>
        </div>
      )}
      <div className="grid grid-cols-2 gap-6">
        <Slider label="Top Dead Band" value={deadTop ?? 0.04} min={dzMin} max={dzMax} step={0.01} unit="mm" onChange={setDeadTop}/>
        <Slider label="Bottom Dead Band" value={deadBottom ?? 0.05} min={dzMin} max={dzMax} step={0.01} unit="mm" onChange={setDeadBottom}/>
      </div>
      <div className="mt-6 flex items-center gap-3">
        <button onClick={handleApplyDead} disabled={!canApply} className={applyBtnCls(canApply)}>
          {globalScope ? "Apply to whole board" : <>Apply to {selectedCount || 0} key{selectedCount === 1 ? "" : "s"}</>}
        </button>
        {confirm ? <ConfirmToast confirm={confirm}/>
          : <span className="font-mono text-[10.5px] uppercase tracking-[0.18em] text-[var(--text-faint)]">
              {globalScope ? "one pair of values for every key — key selection is ignored"
                : canApply ? "writes only the selected keys" : "select keys on the board to enable"}
            </span>}
      </div>
    </div>
  );
}

/* ===== Switch widget ===== */
const SWITCHES = [
  { id: "hm1", name: "HM1", sub: "Magnetic Switch", dot: "#3b82f6",
    maker: "Gateron", travel: "4.0 mm", force: "30 gf", range: "0.1 – 4.0 mm", poles: "Single", life: "100 M" },
  { id: "hh1", name: "HH1", sub: "Magnetic Switch", dot: "#a3a300",
    maker: "Gateron", travel: "3.5 mm", force: "40 gf", range: "0.1 – 3.5 mm", poles: "Single", life: "100 M" },
  { id: "cy1", name: "CY1", sub: "Magnetic Switch", dot: "#cbd5e1",
    maker: "KZZI",    travel: "3.4 mm", force: "35 gf", range: "0.1 – 3.4 mm", poles: "Single", life: "80 M" },
  { id: "tc1", name: "TC1", sub: "TTC Kom",         dot: "#c026d3",
    maker: "TTC",     travel: "3.6 mm", force: "45 gf", range: "0.2 – 3.6 mm", poles: "Dual",   life: "100 M" },
];
function SwitchWidget(ctx) {
  const { switchId, handlePickSwitch } = ctx;

  /* Board awareness (additive): the switch/axis list comes from the registry
     actuation block when the board declares one. The Win60's registry list
     carries the same four ids as the hardcoded list below, and matching ids
     keep the hardcoded display fields verbatim — so the Win60 renders
     byte-identically. A board that declares an EMPTY list (axis ids never
     verified on hardware) gets an honest explanation instead of a picker.
     No board data at all -> today's hardcoded list (fail-open). */
  const bctx = boardCtxOf(ctx);
  const bact = bctx.actuation;
  const boardName = (bctx.board && bctx.board.name) || "this board";
  let switchList = SWITCHES;
  if (bact && Array.isArray(bact.switches)) {
    if (bact.switches.length === 0) {
      return (
        <div>
          <p className="text-[12px] text-[var(--text-dim)] mb-5">
            Select the magnetic switch profile installed in your board. Calibration curves load automatically.
          </p>
          <div className="p-4 rounded-lg border border-[var(--line)] bg-[rgba(5,11,14,0.5)] font-mono text-[11px] text-[var(--text-dim)] leading-relaxed">
            No verified switch list for {boardName} yet — this board selects its magnetic
            axis per key by an id that has never been read back from hardware. Aether
            will not guess axis ids, so the switch picker stays disabled.
          </div>
        </div>
      );
    }
    switchList = bact.switches.map(s => {
      const legacy = SWITCHES.find(x => x.id === s.id);
      return legacy ? { ...s, ...legacy } : s;
    });
  }
  const defaultId = (switchList[0] && switchList[0].id) || "hm1";
  const cur = switchList.find(s => s.id === (switchId || defaultId)) || switchList[0];
  return (
    <div>
      <p className="text-[12px] text-[var(--text-dim)] mb-5">
        Select the magnetic switch profile installed in your board. Calibration curves load automatically.
      </p>
      <div className="grid grid-cols-2 gap-3 mb-5">
        {switchList.map(s => {
          const active = (switchId || defaultId) === s.id;
          return (
          <button key={s.id} onClick={() => handlePickSwitch && handlePickSwitch(s.id)}
            className={`text-left rounded-lg border p-3 transition-all
                        ${active
                          ? "border-[var(--accent)]/50 bg-[var(--accent)]/[0.06] shadow-[0_0_14px_var(--accent-glow)]"
                          : "border-[var(--line)] bg-white/[0.02] hover:border-[color-mix(in_srgb,var(--accent)_30%,transparent)]"}`}>
            <div className="flex items-center gap-2">
              <div className="font-display text-[14px] text-[var(--text)]">{s.name}</div>
              <span className="w-2.5 h-2.5 rounded-full" style={{ background: s.dot, boxShadow: `0 0 8px ${s.dot}` }}/>
            </div>
            <div className="font-mono text-[10px] text-[var(--text-faint)] uppercase tracking-[0.18em] mt-0.5">{s.sub}</div>
          </button>
          );
        })}
      </div>
      <div className="rounded-xl border border-[var(--line)] bg-[rgba(5,11,14,0.5)] p-4">
        <div className="flex items-center gap-2 mb-3">
          <span className="w-2.5 h-2.5 rounded-full" style={{ background: cur.dot, boxShadow: `0 0 8px ${cur.dot}` }}/>
          <span className="font-display text-[13px] text-[var(--text)]">{cur.name}</span>
          <span className="font-mono text-[10px] text-[var(--text-faint)] uppercase tracking-[0.18em]">{cur.maker} · {cur.sub}</span>
        </div>
        <div className="grid grid-cols-2 sm:grid-cols-3 gap-x-6 gap-y-3 font-mono text-[11px]">
          {[
            ["Total Travel", cur.travel || "—"], ["Actuation Range", cur.range || "—"],
            ["Initial Force", cur.force || "—"], ["Sensing", cur.poles ? cur.poles + " Hall" : "—"],
            ["Rated Life", cur.life ? cur.life + " presses" : "—"], ["Tech", "Magnetic / Analog"],
          ].map(([k, v]) => (
            <div key={k}>
              <div className="text-[var(--text-faint)] uppercase tracking-[0.14em] text-[9.5px]">{k}</div>
              <div className="text-[var(--text)] mt-0.5">{v}</div>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}

/* ===== Polling Rate widget ===== */
function PollingWidget(ctx) {
  const { polling, handleSetPolling, pollRestarting } = ctx;
  return (
    <div>
      <p className="text-[12px] text-[var(--text-dim)] mb-5">
        Switch the polling rate of the device. The keyboard will restart and disconnect briefly after switching.
      </p>
      <div className="flex flex-wrap gap-2">
        {[1, 2, 4, 8].map(p => (
          <button key={p} onClick={() => handleSetPolling(p)} disabled={!!pollRestarting}
            className={`px-4 h-9 rounded-md border font-display text-[12px] uppercase tracking-[0.16em] transition-all
                        ${pollRestarting ? "opacity-50 cursor-wait " : ""}
                        ${polling === p
                          ? "border-[var(--accent)] bg-[var(--accent)] text-[var(--accent-fg)] shadow-[0_0_18px_var(--accent-glow)]"
                          : "border-[var(--line)] bg-white/[0.02] text-[var(--text-dim)] hover:border-[color-mix(in_srgb,var(--accent)_30%,transparent)]"}`}>
            {p}KHz
          </button>
        ))}
      </div>
      {pollRestarting && (
        <div data-testid="poll-restarting"
             className="mt-4 inline-flex items-center gap-2 px-3 h-7 rounded-md border border-[var(--accent)]/30 bg-[var(--accent)]/[0.06]">
          <span className="w-1.5 h-1.5 rounded-full bg-[var(--accent)] animate-pulse"/>
          <span className="font-mono text-[10.5px] uppercase tracking-[0.18em] text-[var(--accent)]">Restarting keyboard…</span>
        </div>
      )}
      <div className="mt-6 p-4 rounded-lg border border-[var(--line)] bg-[rgba(5,11,14,0.5)] font-mono text-[11px] text-[var(--text-dim)] leading-relaxed">
        <div><span className="text-[var(--text-faint)]">current</span> · <span className="text-[var(--accent)]">{polling}000 Hz</span> · {(1/polling).toFixed(2)}ms tick</div>
        <div><span className="text-[var(--text-faint)]">latency</span> · ~{(0.5 + 1/polling).toFixed(2)}ms end-to-end</div>
      </div>
    </div>
  );
}

/* ===== Calibration widget ===== */
function CalibrationWidget(ctx) {
  const { calibrating, handleCalibrate } = ctx;

  /* Board awareness (additive): gate on the calibration capability. "wip"
     means the commands are only known from vendor driver source — never
     verified on hardware — and must not be driven. The Win60 flag is a hard
     true (and unknown boards fail open), so it renders exactly as today. */
  const bctx = boardCtxOf(ctx);
  const calState = bctx.capState ? bctx.capState("calibration") : "unknown";
  if (calState === "wip" || calState === "no") {
    const boardName = (bctx.board && bctx.board.name) || "this board";
    return (
      <div>
        <div className="font-display text-[12px] uppercase tracking-[0.18em] text-[var(--text)] mb-3">Key Calibration</div>
        <div className="p-4 rounded-lg border border-[var(--line)] bg-[rgba(5,11,14,0.5)] font-mono text-[11px] text-[var(--text-dim)] leading-relaxed max-w-2xl">
          {calState === "wip"
            ? `Calibration is not yet available on ${boardName} — its protocol is known only from vendor driver source and has not been verified on hardware, so Aether will not drive it.`
            : `${boardName} does not support key calibration.`}
        </div>
      </div>
    );
  }

  return (
    <div>
      <div className="font-display text-[12px] uppercase tracking-[0.18em] text-[var(--text)] mb-3">Key Calibration</div>
      <button onClick={() => handleCalibrate && handleCalibrate(!calibrating)}
        className="px-5 h-10 rounded-md border border-[var(--accent)] bg-[var(--accent)] text-[var(--accent-fg)] font-display text-[12px] uppercase tracking-[0.18em] shadow-[0_0_18px_var(--accent-glow)] mb-5">
        {calibrating ? "Stop Calibration" : "Start Calibration"}
      </button>
      <div className="font-display text-[11px] uppercase tracking-[0.18em] text-[var(--text-dim)] mb-2">Calibration steps:</div>
      <ol className="space-y-2 text-[12px] text-[var(--text-dim)] max-w-2xl">
        {[
          "Click the Start Calibration button",
          "Press the required key (Hit bottom)",
          "Wait for the corresponding key to change color, and the key calibration is complete",
          "Click the Stop Calibration button"
        ].map((step, i) => (
          <li key={i} className="flex items-start gap-3">
            <span className="shrink-0 grid place-items-center w-5 h-5 rounded border border-[var(--accent)]/40 bg-[var(--accent)]/10 text-[var(--accent)] font-mono text-[10px]">{i+1}</span>
            <span>{step}</span>
          </li>
        ))}
      </ol>
    </div>
  );
}

/* ===== Keyboard widget — the board itself, in actuation mode =====
   Same KeyboardPanel the Keymap tab's Key Grid uses (selection is the one
   shared ctx.selectedKeys, so a selection made here is the selection every
   other tab sees), drawn with what the FIRMWARE stores per key: actuation
   point, rapid-trigger press/release (RT keys only), and the live travel
   depth while Travel Test streams. Values come from verify_actuation's
   read-back (on connect and after every Apply), never from the sliders. */
function ActuationKeyboardWidget(ctx) {
  const {
    selectedKeys, setSelectedKeys, perKeyActuation, perKeyTrigger, liveDepths,
    calibrating, calibratedKeys, connected, refreshPerKeyActuation, travelTest,
  } = ctx;
  const KB = window.AetherKeyboard || {};
  const KeyboardPanel = KB.KeyboardPanel;
  const perKeyOverride = useMemo(() => {
    const out = {};
    const act = perKeyActuation || {}, trig = perKeyTrigger || {};
    const codes = new Set([...Object.keys(act), ...Object.keys(trig)]);
    codes.forEach(c => {
      const t = trig[c];
      const rt = !!(t && t.mode && t.mode !== 0);
      out[c] = {
        actuation: act[c] != null ? act[c] : (t ? t.travel_mm : undefined),
        // A fixed-mode key keeps a stored RT pair it does not use: show none.
        rtPress: rt ? t.rt_press_mm : 0,
        rtRelease: rt ? t.rt_release_mm : 0,
      };
    });
    return out;
  }, [perKeyActuation, perKeyTrigger]);
  const known = Object.keys(perKeyOverride).length;
  const [reading, setReading] = useState(false);
  const reread = async () => {
    if (!refreshPerKeyActuation || reading) return;
    setReading(true);
    try { await refreshPerKeyActuation(); } finally { setReading(false); }
  };
  if (typeof KeyboardPanel !== "function") {
    return <div className="font-mono text-[11px] text-[var(--text-faint)] p-2">keyboard layout unavailable</div>;
  }
  const n = selectedKeys ? selectedKeys.size : 0;
  return (
    <div className="flex flex-col gap-2" data-testid="actuation-keyboard">
      <div className="flex items-center justify-between gap-3 font-mono text-[10px] uppercase tracking-[0.18em] text-[var(--text-faint)]">
        <span>
          {n ? <span className="text-[var(--accent)]">{n} selected</span> : "click or drag keys to select"}
          {" · "}actuation mm{" · "}<span className="text-rose-300/90">RT press</span>/<span className="text-emerald-300/90">release</span>
          {" · "}<span className="text-[var(--accent)]/90">live travel</span>{travelTest ? "" : " (Travel Test off)"}
          {" · "}<span className="text-[var(--text)]/80">right-edge line = actuation point</span>
        </span>
        <span className="flex items-center gap-2">
          {!connected ? "offline: values are not from the board"
            : known ? `${known} keys read from the board` : "not read yet"}
          <button onClick={reread} disabled={!connected || reading}
            className="px-2 h-6 rounded border border-[var(--line)] bg-white/[0.02] text-[var(--text-dim)] hover:text-[var(--text)] disabled:opacity-40">
            {reading ? "Reading…" : "Re-read"}
          </button>
        </span>
      </div>
      {React.createElement(KeyboardPanel, {
        mode: "actuation",
        layer: "default",
        selectedKeys, setSelectedKeys,
        // Keys the board has not reported yet are unknown: a dash and no RT.
        // Never the slider's value, which made moving it look like every key
        // had been rewritten.
        actuationPoint: null, rtPress: 0, rtRelease: 0,
        perKeyOverride,
        liveDepths,
        showPill: false,
        compact: true,
        calibrating: !!calibrating,
        calibratedCodes: calibratedKeys,
      })}
    </div>
  );
}

/* ---- default placement ----
   Geometry persists per widget in localStorage and is written the first time
   a widget mounts, so every user who has opened this tab has saved entries.
     * none saved, or every saved entry is still exactly a default this app
       shipped (never moved/resized/minimized): use NEW_DEFAULTS below the
       keyboard. The untouched entries are dropped so they apply (nothing the
       user chose is lost).
     * anything customised: keep every saved entry as it is; if the keyboard
       widget was never placed, put it under the lowest widget. */
const OLD_DEFAULTS = {
  travel: { x: 40,  y: 32,  w: 680, h: 430 },
  dead:   { x: 736, y: 32,  w: 460, h: 300 },
  switch: { x: 736, y: 352, w: 460, h: 430 },
  poll:   { x: 40,  y: 488, w: 380, h: 300 },
  calib:  { x: 440, y: 488, w: 456, h: 360 },
};
// OLD_DEFAULTS overlapped Switch and Calibration; these do not.
const NEW_DEFAULTS = {
  ...OLD_DEFAULTS,
  poll:  { x: 40,  y: 488, w: 300, h: 300 },
  calib: { x: 356, y: 488, w: 364, h: 360 },
};
const KB_H = 440, KB_GAP = 20;
const KB_TOP = { x: 40, y: 32, w: 1156, h: KB_H };
const shifted = (d) => ({ ...d, y: d.y + KB_H + KB_GAP });
const shiftAll = (set) =>
  Object.fromEntries(Object.entries(set).map(([id, d]) => [id, shifted(d)]));
// True when a saved entry is exactly `d`: never moved, resized or minimized.
const isAt = (g, d) => {
  const p = (g && g.pos) || {}, s = (g && g.size) || {};
  return !!g && !g.minimized && p.x === d.x && p.y === d.y && s.w === d.w && s.h === d.h;
};
const planLayout = (storage) => {
  const geoKey = (id) => `aether-wgt:actuation:${id}`;
  const saved = {};
  const fresh = { defaults: shiftAll(NEW_DEFAULTS), keyboard: KB_TOP, migrated: false };
  let kb = null;
  try {
    if (!storage) return fresh;
    const rawKb = storage.getItem(geoKey("keyboard"));
    if (rawKb) kb = JSON.parse(rawKb);
    Object.keys(OLD_DEFAULTS).forEach(id => {
      const raw = storage.getItem(geoKey(id));
      if (raw) saved[id] = JSON.parse(raw);
    });
  } catch { return fresh; }
  // Where an untouched entry sits: below the keyboard if it was already
  // placed, at the pre-keyboard position otherwise.
  const shipped = kb ? [shiftAll(OLD_DEFAULTS), shiftAll(NEW_DEFAULTS)] : [OLD_DEFAULTS];
  const untouched = (!kb || isAt(kb, KB_TOP)) && shipped.some(set =>
    Object.entries(saved).every(([id, g]) => isAt(g, set[id])));
  if (untouched) {
    try { Object.keys(saved).forEach(id => storage.removeItem(geoKey(id))); } catch {}
    return { ...fresh, migrated: Object.keys(saved).length > 0 };
  }
  if (kb) return fresh;   // saved entries win over these defaults
  let bottom = 0;
  Object.entries(OLD_DEFAULTS).forEach(([id, d]) => {
    const g = saved[id];
    if (g && g.minimized) return;
    const y = g && g.pos ? g.pos.y : d.y, h = g && g.size ? g.size.h : d.h;
    bottom = Math.max(bottom, (y || 0) + (h || 0));
  });
  return { defaults: OLD_DEFAULTS, keyboard: { ...KB_TOP, y: bottom + KB_GAP }, migrated: false };
};
let LAYOUT;
try { LAYOUT = planLayout(window.localStorage); }
catch { LAYOUT = planLayout(null); }
const D = LAYOUT.defaults;

const ACTUATION_WIDGETS = [
  { id: "keyboard", title: "Keyboard",    default: LAYOUT.keyboard, min: { w: 640, h: 300 }, render: ActuationKeyboardWidget },
  { id: "travel",  title: "Travel",       default: D.travel, min: { w: 420, h: 320 }, render: TravelWidget },
  { id: "dead",    title: "Dead Band",    default: D.dead,   min: { w: 320, h: 240 }, render: DeadBandWidget },
  { id: "switch",  title: "Switch",       default: D.switch, min: { w: 340, h: 300 }, render: SwitchWidget },
  { id: "poll",    title: "Polling Rate", default: D.poll,   min: { w: 300, h: 240 }, render: PollingWidget },
  { id: "calib",   title: "Calibration",  default: D.calib,  min: { w: 340, h: 280 }, render: CalibrationWidget },
];

window.AetherWorkspaces = window.AetherWorkspaces || {};
window.AetherWorkspaces.ACTUATION_WIDGETS = ACTUATION_WIDGETS;
// Pure board-awareness helpers exported for verification (no UI reads these).
window.AetherWorkspaces.ACTUATION_BOARD = { SWITCHES, rangeOr, boardCtxOf, planLayout, OLD_DEFAULTS };
})();
