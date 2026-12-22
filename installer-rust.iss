; Build the release exe with cargo build --offline --release --manifest-path rust\Cargo.toml -p aether-app.
; Compile with ISCC.exe installer-rust.iss. Override MyAppVersion and MyAppBinary with /D.

#ifndef MyAppVersion
#define MyAppVersion     "0.7.0-dev"
#endif
#ifndef MyAppBinary
#define MyAppBinary      "rust\target\release\aether-he.exe"
#endif

; A release must bundle the gamepad driver: the exe pins its hash at cargo build time
; (rust/aether-host/build.rs reads the same vendor\ViGEmBus_Setup.exe) and without the file
; the upgraded app loses the gamepad that the Python build shipped. Release CI passes
; /DRequireViGEm so a missing file stops the compile instead of silently dropping it.
#ifdef RequireViGEm
#if !FileExists("vendor\ViGEmBus_Setup.exe")
#error vendor\ViGEmBus_Setup.exe is missing (RequireViGEm): download it before compiling a release installer.
#endif
#endif

#define MyAppName        "AETHER HE"
#define MyAppPublisher   "MrWhosNexus"
#define MyAppURL         "https://github.com/MrWhosNexus/Aether-HE"
#define MyAppExeName     "AetherHE.exe"
#define MyOutputDir      "dist"

[Setup]
AppId={{F3A4D8C2-6E22-4F4B-8C5E-7B8A1E2D3F40}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
DefaultDirName={autopf}\AetherHE
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#MyOutputDir}
OutputBaseFilename=AetherHE-Setup
SetupIconFile=ui\assets\logo.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
CloseApplications=force
RestartApplications=no
; Shown on interactive installs (silent auto-updates skip the wizard pages).
LicenseFile=LICENSE
InfoBeforeFile=docs\legal\INSTALL_NOTICE.txt

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Additional shortcuts:"
Name: "startmenuicon"; Description: "Create a Start &Menu shortcut"; GroupDescription: "Additional shortcuts:"; Flags: checkedonce
Name: "autostart"; Description: "Start {#MyAppName} when I sign in to Windows"; GroupDescription: "Startup:"; Flags: unchecked
#if FileExists("vendor\ViGEmBus_Setup.exe")
Name: "installvigem"; Description: "Install ViGEmBus driver (needed for virtual gamepad)"; GroupDescription: "Drivers:"; Flags: checkedonce
#endif

[InstallDelete]
Type: filesandordirs; Name: "{app}\_internal"

[Files]
Source: "{#MyAppBinary}"; DestDir: "{app}"; DestName: "{#MyAppExeName}"; Flags: ignoreversion
Source: "ui\index_runtime.html"; DestDir: "{app}\ui"; Flags: ignoreversion
Source: "ui\tray_panel.html"; DestDir: "{app}\ui"; Flags: ignoreversion
Source: "ui\keymap.json"; DestDir: "{app}\ui"; Flags: ignoreversion
Source: "ui\assets\*"; DestDir: "{app}\ui\assets"; Flags: ignoreversion recursesubdirs
Source: "ui\layouts\*.json"; DestDir: "{app}\ui\layouts"; Flags: ignoreversion
Source: "data\board_registry.json"; DestDir: "{app}\data"; Flags: ignoreversion
#if FileExists("vendor\ViGEmBus_Setup.exe")
Source: "vendor\ViGEmBus_Setup.exe"; DestDir: "{app}\vendor"; Flags: ignoreversion
#endif

; License, notices, privacy and AI disclosure travel with every install (GPL-3.0 sec. 4-6).
Source: "LICENSE"; DestDir: "{app}\legal"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "NOTICE.md"; DestDir: "{app}\legal"; Flags: ignoreversion
Source: "PRIVACY.md"; DestDir: "{app}\legal"; Flags: ignoreversion
Source: "AI_DISCLOSURE.md"; DestDir: "{app}\legal"; Flags: ignoreversion
Source: "THIRD_PARTY_NOTICES.md"; DestDir: "{app}\legal"; Flags: ignoreversion
Source: "third_party\makes_sense\LICENSE"; DestDir: "{app}\legal"; DestName: "MAKES_SENSE_HALO_LICENSE.txt"; Flags: ignoreversion
Source: "third_party\makes_sense\APACHE-2.0.txt"; DestDir: "{app}\legal"; DestName: "MAKES_SENSE_APACHE-2.0.txt"; Flags: ignoreversion
Source: "docs\legal\INSTALL_NOTICE.txt"; DestDir: "{app}\legal"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"; Tasks: startmenuicon
Name: "{group}\Uninstall {#MyAppName}"; Filename: "{uninstallexe}"; Tasks: startmenuicon
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; Auto-start at login if the user asked for it.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "AetherHE"; ValueData: """{app}\{#MyAppExeName}"" --autostart"; Flags: uninsdeletevalue; Tasks: autostart

[Run]
; ViGEmBus kernel driver (silent /quiet install). Skipped if user unchecked.
#if FileExists("vendor\ViGEmBus_Setup.exe")
Filename: "{app}\vendor\ViGEmBus_Setup.exe"; Parameters: "/quiet /norestart"; StatusMsg: "Installing ViGEmBus driver..."; Flags: waituntilterminated; Tasks: installvigem
#endif
; Offer to launch on Finish. runasoriginaluser: Setup runs elevated
; (PrivilegesRequired=admin) and without this flag the launched app was
; elevated too — every later normal launch (shortcut, autostart) then found an
; instance it could not reach across the elevation boundary and exited.
Filename: "{app}\{#MyAppExeName}"; Description: "Launch {#MyAppName}"; Flags: nowait postinstall skipifsilent runasoriginaluser

Filename: "{app}\{#MyAppExeName}"; Flags: nowait runasoriginaluser; Check: ShouldRelaunchSilently

[UninstallRun]
; Best-effort cleanup of the autostart key (the [Registry] uninsdeletevalue
; already handles it, but if the user enabled autostart from inside the app
; it lives under the same value name).
Filename: "{cmd}"; Parameters: "/C reg delete HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v AetherHE /f"; Flags: runhidden


[Code]
function HasSetupSwitch(Switch: String): Boolean;
var
  I: Integer;
begin
  Result := True;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), Switch) = 0 then
      Exit;
  Result := False;
end;

function ShouldRelaunchSilently: Boolean;
begin
  Result := WizardSilent and not HasSetupSwitch('/NORELAUNCH');
end;

