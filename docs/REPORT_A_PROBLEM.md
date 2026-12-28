# Report a keyboard problem

**Aether Capture** (`AetherCapture.exe`, Windows only) is a separate small tool
that works even when Aether cannot start or see your keyboard. It saves one zip
that you attach to a GitHub issue. It never uploads the zip.

Get it from the [latest release](https://github.com/MrWhosNexus/Aether-HE/releases/latest).
If that release does not include `AetherCapture.exe` yet, say so in an issue.

## Before you start

Exit Aether (tray icon > **Exit**), because it swallows the keyboard's replies.
Run both programs normally, not as administrator.

## The four screens

1. **1. Pick your keyboard.** Each line starts with `Recognised: <name>` or
   `Unknown board (read-only)`. Not listed? Plug it in and press **Refresh**, or
   just press **Next**.
2. **2. What went wrong?** Choose one of "Aether does not detect the keyboard",
   "It is detected, but settings don't apply", "Lighting" or "Something else",
   and describe it in a few words.
3. **3. Capture.** Press **Start capture**, then press every key once, then
   **Next**. **Do not type passwords or anything private**: the file records
   which keys you press and when, and you will post it publicly.
   For a recognised board, **Let the tool ask the board read-only questions**
   is ticked by default. This gives the most useful report. A supported,
   recognised keyboard is then sent read-only questions, plus the request that
   turns on its key-travel stream if it has one (see
   [SECURITY.md](../SECURITY.md) for the conditions). Untick the box before
   pressing Start to keep the capture passive. Unknown keyboards are never sent
   anything, and the `--cli` mode sends nothing.
4. **4. Review and save.** Press **Show** next to each file to read it. Then
   press **Save and open issue**.

The zip is saved in `%LOCALAPPDATA%\AetherHE\diagnostics\`. The folder and a
pre-filled GitHub issue open. **Drag the zip into the issue** and submit it.

Opening that page sends the pre-filled text (keyboard name, firmware, Aether
version, Windows version and your description) to GitHub in the web address,
even if you never submit. See [PRIVACY.md](../PRIVACY.md).

## Limits

- An unknown board is only listened to. Windows may not let any program read
  some interfaces, so the capture can show 0 reports. Send the zip anyway: the
  device list still helps.
- Some boards the app supports, including the wired MINI 60 HE PRO, show as
  unknown here and are capture-only.
- If Aether runs as administrator the tool cannot tell it is running, so close
  it yourself.

## What AULA's own software sends

The tool does not record that. If asked for it, open the vendor's web driver in
Chrome or Edge, change one setting, and copy the HID lines from
`chrome://device-log` into the issue, or record the USB traffic with USBPcap.
Both can contain key presses, so type nothing private.
