; Установщик Screenshotter (Inno Setup 6).
; Сборка: cargo build --release, затем ISCC /DAppVersion=0.1.0 installer\screenshotter.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{6F2B4C1E-8D3A-4E57-9B1F-2A7C5D9E0F31}
AppName=Screenshotter
AppVersion={#AppVersion}
AppPublisher=Drachev Alexey
AppPublisherURL=https://github.com/xelaand/screenshotter
; только для текущего пользователя, без прав администратора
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
; работающую программу закрываем сами (см. PrepareToInstall)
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
; без skipifsilent: при тихом обновлении новая версия запускается сама
Filename: "{app}\screenshotter.exe"; Description: "Запустить Screenshotter"; Flags: nowait postinstall

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM screenshotter.exe"; Flags: runhidden; RunOnceId: "StopApp"

[Code]
// Закрываем работающую программу, иначе её файл не заменить.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM screenshotter.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Sleep(300);
  Result := '';
end;
