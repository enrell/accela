; Installer for Windows, built with Inno Setup 6:
;   iscc /DVersion=0.2.0 /DArch=x64 /DFiles=C:\path\to\files packaging\windows\accela.iss
; Per user, no administrator needed. /DFiles holds accela.exe, conpty.dll, OpenConsole.exe
; and the licenses.
#ifndef Version
  #error Version is required
#endif
#ifndef Arch
  #define Arch "x64"
#endif

[Setup]
AppId={{6B0C5F0E-4C0B-4B7E-9C55-ACCE1A7E3B11}
AppName=accela
AppVersion={#Version}
AppPublisher=enrell
AppPublisherURL=https://github.com/enrell/accela
DefaultDirName={localappdata}\Programs\accela
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
MinVersion=10.0.17763
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
OutputBaseFilename=accela-v{#Version}-{#Arch}-setup
SetupIconFile=..\..\assets\accela.ico
UninstallDisplayIcon={app}\accela.exe
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
ChangesEnvironment=yes
CloseApplications=yes

[Tasks]
Name: contextmenu; Description: "Add ""Open in accela"" to the folder menu"
Name: path; Description: "Add accela to PATH"
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#Files}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{userprograms}\accela"; Filename: "{app}\accela.exe"; WorkingDir: "{%USERPROFILE}"; AppUserModelID: "enrell.accela"
Name: "{userdesktop}\accela"; Filename: "{app}\accela.exe"; WorkingDir: "{%USERPROFILE}"; AppUserModelID: "enrell.accela"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Classes\Directory\shell\accela"; ValueType: string; ValueData: "Open in accela"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\shell\accela"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\accela.exe"""; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\shell\accela\command"; ValueType: string; ValueData: """{app}\accela.exe"" -d ""%V\."""; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\Background\shell\accela"; ValueType: string; ValueData: "Open in accela"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\Background\shell\accela"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\accela.exe"""; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\Background\shell\accela\command"; ValueType: string; ValueData: """{app}\accela.exe"" -d ""%V\."""; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Drive\shell\accela"; ValueType: string; ValueData: "Open in accela"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Drive\shell\accela"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\accela.exe"""; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Drive\shell\accela\command"; ValueType: string; ValueData: """{app}\accela.exe"" -d ""%V\."""; Tasks: contextmenu
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Tasks: path; Check: NotInPath

[Run]
Filename: "{app}\accela.exe"; Description: "{cm:LaunchProgram,accela}"; Flags: nowait postinstall skipifsilent
; "Restart to update": the silent run opens accela again.
Filename: "{app}\accela.exe"; WorkingDir: "{%USERPROFILE}"; Flags: nowait; Check: Relaunch

[Code]
function OpenProcess(Access: DWORD; Inherit: BOOL; Id: DWORD): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function WaitForSingleObject(Handle: THandle; Milliseconds: DWORD): DWORD;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall';

// accela updating itself passes its process id: wait for it to end before replacing it.
function InitializeSetup: Boolean;
var
  Id: Integer;
  Process: THandle;
begin
  Result := True;
  Id := StrToIntDef(ExpandConstant('{param:WAITPID|0}'), 0);
  if Id = 0 then
    exit;
  Process := OpenProcess($00100000, False, Id);
  if Process <> 0 then
  begin
    WaitForSingleObject(Process, 30000);
    CloseHandle(Process);
  end;
end;

function Relaunch: Boolean;
begin
  Result := ExpandConstant('{param:RELAUNCH|0}') = '1';
end;

function UserPath: string;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Result) then
    Result := '';
end;

function NotInPath: Boolean;
begin
  Result := Pos(';' + Lowercase(ExpandConstant('{app}')) + ';', ';' + Lowercase(UserPath) + ';') = 0;
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Path: string;
  At: Integer;
begin
  if Step <> usPostUninstall then
    exit;
  Path := ';' + UserPath + ';';
  At := Pos(';' + Lowercase(ExpandConstant('{app}')) + ';', Lowercase(Path));
  if At > 0 then
  begin
    Delete(Path, At, Length(ExpandConstant('{app}')) + 1);
    RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Copy(Path, 2, Length(Path) - 2));
  end;
end;
