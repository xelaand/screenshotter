; Установщик Screenshoter (Inno Setup 6).
; Сборка: cargo build --release, затем ISCC /DAppVersion=0.1.0 installer\screenshoter.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{6F2B4C1E-8D3A-4E57-9B1F-2A7C5D9E0F31}
AppName=Screenshoter
AppVersion={#AppVersion}
AppPublisher=Drachev Alexey
AppPublisherURL=https://github.com/xelaand/screenshoter
; только для текущего пользователя, без прав администратора
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Screenshoter
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=screenshoter-setup
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\screenshoter.exe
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
Source: "..\target\release\screenshoter.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Screenshoter"; Filename: "{app}\screenshoter.exe"

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Screenshoter"; ValueData: """{app}\screenshoter.exe"""; Tasks: autostart; Flags: uninsdeletevalue

[Run]
; без skipifsilent: при тихом обновлении новая версия запускается сама
Filename: "{app}\screenshoter.exe"; Description: "Запустить Screenshoter"; Flags: nowait postinstall

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM screenshoter.exe"; Flags: runhidden; RunOnceId: "StopApp"

[Code]
// Закрываем работающую программу, иначе её файл не заменить.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM screenshoter.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Sleep(300);
  Result := '';
end;
