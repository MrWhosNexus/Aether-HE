"""The four-screen tkinter wizard. Logic lives in capture_tool.flow and probe."""
import os
import shutil
import tempfile
import tkinter as tk
import webbrowser
from tkinter import messagebox, ttk

import boards
import boot
from capture_tool import bundle, collect, flow, probe

PROBLEMS = (("not-detected", "Aether does not detect the keyboard"),
            ("settings-not-applied", "It is detected, but settings don't apply"),
            ("lighting", "Lighting"),
            ("other", "Something else"))
PASSWORD_WARNING = (
    "Don't type passwords or anything private while capturing: the file records "
    "which keys you press and when, and it is posted publicly on GitHub with "
    "your report.")
OPT_IN = "Let the tool ask the board read-only questions"
NOTHING_SENT = "Nothing is sent. Attach this file yourself."
ASKING = "Asking the board, please wait"
_POLL_MS = 100


def row_label(row):
    """One line of the keyboard list."""
    profile = row["profile"]
    status = f"Recognised: {profile.name}" if profile else "Unknown board (read-only)"
    return (f"{status}  |  {row['product'] or '(no name)'}  |  "
            f"{row['vid']}:{row['pid']}  interface {row['interface_number']}  "
            f"({', '.join(row['usage_pages'])})")


class App:
    def __init__(self, root, *, enumerate_fn=None, data_dir=None):
        if enumerate_fn is None:
            import hid
            enumerate_fn = hid.enumerate
        self.root = root
        self.enumerate_fn = enumerate_fn
        self.data_dir = data_dir or boot.user_data_dir()
        self.registry = boards.load_registry()
        self.rows, self.row = [], None
        self.category = tk.StringVar(root, PROBLEMS[0][0])
        self.text = ""
        self.opt_in = tk.BooleanVar(root, True)
        self.runner = self.last_runner = None
        self.reports, self.probe_results = [], []
        self.armed, self.refused = False, None
        self.scratch = tempfile.mkdtemp(prefix="aether-capture-")
        self.frame = None

        root.title("Aether Capture")
        root.geometry("760x500")
        root.protocol("WM_DELETE_WINDOW", self.close)
        root.report_callback_exception = self._error
        self.show_pick()

    def _error(self, kind, value, _tb):
        messagebox.showerror("Aether Capture", f"{kind.__name__}: {value}",
                             parent=self.root)

    # ---- shared widgets ----
    def _screen(self, title):
        if self.frame:
            self.frame.destroy()
        self.frame = ttk.Frame(self.root, padding=16)
        self.frame.pack(fill="both", expand=True)
        ttk.Label(self.frame, text=title, font=("", 14, "bold")).pack(anchor="w")
        return self.frame

    def _say(self, text="", **kw):
        label = ttk.Label(self.frame, text=text, wraplength=720, justify="left", **kw)
        label.pack(anchor="w", pady=4)
        return label

    def _nav(self, back=None, forward=None, label="Next"):
        bar = ttk.Frame(self.frame)
        bar.pack(side="bottom", fill="x")
        if back:
            ttk.Button(bar, text="Back", command=back).pack(side="left")
        button = None
        if forward:
            button = ttk.Button(bar, text=label, command=forward)
            button.pack(side="right")
        self.nav_buttons = bar.winfo_children()
        return button

    # ---- 1: pick ----
    def show_pick(self):
        frame = self._screen("1. Pick your keyboard")
        try:
            self.rows = flow.device_rows(self.enumerate_fn, self.registry)
            failure = None
        except Exception as e:
            self.rows, failure = [], f"Could not list devices: {e}"
        self._say(failure or "Choose the keyboard that has the problem. If it is "
                  "not listed, plug it in and press Refresh, or just press Next.")
        self._nav(forward=self.leave_pick)
        ttk.Button(frame, text="Refresh", command=self.show_pick).pack(
            side="bottom", anchor="w", pady=4)
        self.listbox = tk.Listbox(frame, exportselection=False)
        self.listbox.pack(fill="both", expand=True)
        for row in self.rows:
            self.listbox.insert("end", row_label(row))
        if self.rows:
            self.listbox.selection_set(0)

    def leave_pick(self):
        picked = self.listbox.curselection()
        self.row = self.rows[picked[0]] if picked else None
        self.opt_in.set(True)
        self.reports, self.probe_results = [], []
        self.armed, self.refused = False, None
        self.show_problem()

    # ---- 2: what went wrong ----
    def show_problem(self):
        frame = self._screen("2. What went wrong?")
        for value, label in PROBLEMS:
            ttk.Radiobutton(frame, text=label, value=value,
                            variable=self.category).pack(anchor="w")
        self._say("Describe it in a few words:")
        self._nav(back=self.leave_problem_back, forward=self.leave_problem)
        self.entry = tk.Text(frame, height=6, wrap="word")
        self.entry.pack(fill="both", expand=True, pady=4)
        self.entry.insert("1.0", self.text)

    def _keep_text(self):
        self.text = self.entry.get("1.0", "end").strip()

    def leave_problem_back(self):
        self._keep_text()
        self.show_pick()

    def leave_problem(self):
        self._keep_text()
        if self.row:
            self.show_capture()
        else:
            self.show_review()

    # ---- 3: capture ----
    def show_capture(self):
        frame = self._screen("3. Capture")
        profile = self.row["profile"]
        self._say("Press Start capture.")
        self._say(PASSWORD_WARNING, foreground="#a05a00")
        if collect.aether_running():
            self._say("Aether is running. Exit it first (tray icon > Exit), "
                      "because it swallows the keyboard's replies.",
                      foreground="#b00020")
        if profile:
            ttk.Checkbutton(frame, text=OPT_IN, variable=self.opt_in).pack(anchor="w")
        self.start_button = ttk.Button(frame, text="Start capture",
                                       command=self.start_capture)
        self.start_button.pack(anchor="w", pady=8)
        self.status = self._say()
        self._nav(back=self.leave_capture_back, forward=self.leave_capture)

    def start_capture(self):
        # A cancelled start may still be probing: never run two on one board.
        if self.last_runner and not self.last_runner.done:
            self.status.config(text="Still finishing the previous capture, "
                                    "try again in a moment.")
            return
        self.start_button.state(["disabled"])
        self.reports, self.probe_results = [], []
        self.armed, self.refused = False, None
        profile, path = self.row["profile"], self.row["path"]
        opt_in, enumerate_fn = bool(self.opt_in.get()), self.enumerate_fn
        self.started_opt_in = opt_in    # the box stays clickable while capturing
        self.runner = self.last_runner = flow.SessionRunner(lambda: probe.start_session(
            profile, path, opt_in=opt_in, enumerate_fn=enumerate_fn))
        self._allow_nav(False)
        self.status.config(text=ASKING)
        self._poll(self.runner)

    def _allow_nav(self, allowed):
        for button in self.nav_buttons:
            button.state(["!disabled" if allowed else "disabled"])

    def _asking(self):
        """Is the board still being probed? Cancelling now would lose the record
        of frames already sent."""
        runner = self.runner
        return bool(runner) and runner.session is None and runner.error is None

    def _poll(self, runner):
        if runner is not self.runner:
            return              # cancelled: the screen is gone
        if runner.error:
            self._allow_nav(True)
            self.refused = f"capture failed: {runner.error}"
            self.status.config(text=self.refused + "\nPick another interface, "
                               "or press Next to save without a capture.")
            return
        session = runner.session
        if session:
            self._allow_nav(True)
            self.armed, self.refused = session.armed, session.refused
            self.probe_results = session.probe
            self.reports += session.drain()
            note = f"\n{self.refused}" if self.refused else ""
            if session.armed:
                lead = "Press every key once."
            elif (self.row["profile"] and not self.started_opt_in
                  and not session.refused):
                lead = ("Key presses are NOT being recorded. To record them, "
                        "press Back, then Next, tick the box and press Start "
                        "capture.")
            else:
                lead = ("This capture is read-only, so key presses may not be "
                        "recorded.")
            self.status.config(
                text=f"{lead} Capturing: {len(self.reports)} reports.{note}")
        self.root.after(_POLL_MS, self._poll, runner)

    def stop_capture(self):
        """Stop and keep what was captured. Safe to call with none running."""
        runner, self.runner = self.runner, None
        if not runner:
            return
        session = runner.session
        runner.cancel()
        if session:
            self.reports += session.drain()

    def leave_capture_back(self):
        if self._asking():
            return
        self.stop_capture()
        self.show_problem()

    def leave_capture(self):
        if self._asking():
            return
        self.stop_capture()
        self.show_review()

    # ---- 4: review and save ----
    def show_review(self):
        frame = self._screen("4. Review and save")
        report = flow.build_report(
            self.rows, self.row, self.category.get(), self.text,
            data_dir=self.data_dir, armed=self.armed, reports=self.reports,
            probe_results=self.probe_results, refused=self.refused)
        staged = flow.stage(report, self.data_dir, self.scratch)
        self._say("These files will be in the zip:")
        for name, content in flow.staged_files(staged):
            line = ttk.Frame(frame)
            line.pack(fill="x", anchor="w")
            ttk.Button(line, text="Show",
                       command=lambda n=name, c=content: self.show_file(n, c)).pack(
                           side="left")
            ttk.Label(line, text=f"  {name}  ({len(content)} characters)").pack(
                side="left")
        self._say(NOTHING_SENT, font=("", 11, "bold"))
        self.saved_label = self._say()
        self.save_button = self._nav(
            back=self.show_capture if self.row else self.show_problem,
            forward=lambda: self.save(staged, report), label="Save and open issue")

    def show_file(self, name, content):
        window = tk.Toplevel(self.root)
        window.title(name)
        bar = ttk.Scrollbar(window)
        bar.pack(side="right", fill="y")
        box = tk.Text(window, wrap="word", yscrollcommand=bar.set)
        box.pack(side="left", fill="both", expand=True)
        bar.config(command=box.yview)
        box.insert("1.0", content)
        box.config(state="disabled")

    def save(self, staged, report):
        path = flow.save(staged, report, self.data_dir)
        self.save_button.state(["disabled"])
        self.saved_label.config(text=f"Saved to {path}\n{NOTHING_SENT}")
        if hasattr(os, "startfile"):
            os.startfile(os.path.dirname(path))
        url = flow.issue_link(report)
        if bundle.is_issue_url(url):
            webbrowser.open(url)

    def close(self):
        try:
            self.stop_capture()
        finally:
            shutil.rmtree(self.scratch, ignore_errors=True)
            self.root.destroy()


def run():
    root = tk.Tk()
    app = App(root)
    try:
        root.mainloop()
    finally:
        # A session must never outlive the window with the stream armed.
        try:
            if app.runner:
                app.runner.cancel()
        finally:
            shutil.rmtree(app.scratch, ignore_errors=True)
