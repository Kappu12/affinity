#ifndef AppVersion
  #error AppVersion must be supplied by the release script
#endif
[Setup]
AppId={{BB910825-23D1-43DE-A4FC-332694F3545E}
AppName=Affinity
AppVersion={#AppVersion}
AppPublisher=Affinity contributors
AppVerName=Affinity {#AppVersion}
VersionInfoVersion={#AppVersion}.0
VersionInfoDescription=Affinity for Windows Setup
DefaultDirName={autopf}\Affinity
PrivilegesRequired=admin
UsePreviousAppDir=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
DisableProgramGroupPage=yes
DisableDirPage=yes
UninstallDisplayIcon={app}\affinity-ui.exe
SetupIconFile=..\target\package\affinity.ico
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
OutputDir=..\target\package
OutputBaseFilename=Affinity-{#AppVersion}-Windows-x64-Setup
CloseApplications=yes
RestartApplications=no
ChangesEnvironment=no

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked
Name: "signin"; Description: "Start Affinity as administrator in the tray when I sign in"

[Files]
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\affinity-ui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\affinity.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\CLI.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Affinity"; Filename: "{app}\affinity-ui.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\Affinity"; Filename: "{app}\affinity-ui.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\affinity-ui.exe"; Description: "Open Affinity"; Flags: postinstall nowait skipifsilent runascurrentuser

[UninstallRun]
Filename: "{app}\affinity.exe"; Parameters: "startup off"; Flags: runhidden waituntilterminated; RunOnceId: "AffinityStartup"

[Code]
procedure CurStepChanged(CurStep: TSetupStep);
var
  ExitCode: Integer;
  Mode: String;
begin
  if CurStep <> ssPostInstall then Exit;
  if WizardIsTaskSelected('signin') then Mode := 'on' else Mode := 'off';
  if not Exec(ExpandConstant('{app}\affinity.exe'), 'startup ' + Mode, '', SW_HIDE, ewWaitUntilTerminated, ExitCode)
     or (ExitCode <> 0) then
    SuppressibleMsgBox('Affinity was installed. Windows could not update automatic startup. Use Settings to try again.', mbInformation, MB_OK, IDOK);
end;
