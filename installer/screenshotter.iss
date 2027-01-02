; Screenshotter installer (Inno Setup 6).
; Build: cargo build --release, then ISCC /DAppVersion=0.1.0 installer\screenshotter.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{6F2B4C1E-8D3A-4E57-9B1F-2A7C5D9E0F31}
AppName=Screenshotter
AppVersion={#AppVersion}
AppPublisher=Drachev Alexey
AppPublisherURL=https://github.com/xelaand/screenshotter
; for the current user only, without administrator rights
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Screenshotter
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=screenshotter-setup
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\screenshotter.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
; we close the running app ourselves (see PrepareToInstall)
CloseApplications=no

[Languages]
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "autostart"; Description: "Запускать при входе в Windows"

[Files]
Source: "..\target\release\screenshotter.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Screenshotter"; Filename: "{app}\screenshotter.exe"

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Screenshotter"; ValueData: """{app}\screenshotter.exe"""; Tasks: autostart; Flags: uninsdeletevalue

[Run]
; no skipifsilent: on a silent update the new version starts by itself
Filename: "{app}\screenshotter.exe"; Description: "Запустить Screenshotter"; Flags: nowait postinstall

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM screenshotter.exe"; Flags: runhidden; RunOnceId: "StopApp"

[Code]
// Close the running app, otherwise its file cannot be replaced.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM screenshotter.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Sleep(300);
  Result := '';
end;
