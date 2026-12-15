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
DefaultDirName={localappdata}\Programs\Affinity
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
DisableProgramGroupPage=yes
DisableDirPage=auto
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
Name: "signin"; Description: "Start Affinity in the tray when I sign in"; Flags: unchecked

[Files]
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\affinity-ui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\affinity.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\CLI.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Affinity"; Filename: "{app}\affinity-ui.exe"; WorkingDir: "{app}"
Name: "{userdesktop}\Affinity"; Filename: "{app}\affinity-ui.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\affinity-ui.exe"; Description: "Open Affinity"; Flags: postinstall nowait skipifsilent

[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

function StartupCommand: String;
begin
  Result := '"' + ExpandConstant('{app}\affinity-ui.exe') + '" --minimized';
end;

function OwnsStartup: Boolean;
var
  Existing: String;
begin
  Result := RegQueryStringValue(HKCU, RunKey, 'AffinityUI', Existing)
    and (CompareText(Existing, StartupCommand) = 0);
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  if (CurPageID = wpSelectTasks) and OwnsStartup and not WizardSilent then
    WizardForm.TasksList.Checked[1] := True;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ExitCode: Integer;
begin
  if CurStep <> ssPostInstall then Exit;
  if WizardIsTaskSelected('signin') then begin
    if not Exec(ExpandConstant('{app}\affinity.exe'), 'startup on', '', SW_HIDE, ewWaitUntilTerminated, ExitCode)
       or (ExitCode <> 0) then
      SuppressibleMsgBox('Affinity was installed. Windows could not register automatic startup. Use Settings to try again.', mbInformation, MB_OK, IDOK);
  end else if not WizardSilent and OwnsStartup then
    RegDeleteValue(HKCU, RunKey, 'AffinityUI');
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usUninstall) and OwnsStartup then
    RegDeleteValue(HKCU, RunKey, 'AffinityUI');
end;
