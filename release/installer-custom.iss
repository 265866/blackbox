#define PrivilegesRequired "admin"

[Setup]
SetupArchitecture=x64
ChangesEnvironment=yes
UsePreviousAppDir=no
AllowNoIcons=yes

[Tasks]
Name: "recorder"; Description: "Install and start the background recorder"; GroupDescription: "Start with Windows:"

[Messages]
SelectTasksDesc=Choose how blackbox runs on this PC.
SelectTasksLabel2=Setup adds blackbox to the system PATH. The recorder starts with Windows. Clearing this option removes a recorder installed by setup and keeps your data.
FinishedLabel=Setup installed blackbox. Open a new terminal and run blackbox status or blackbox doctor.

[Code]
#include "path.iss"

const
  ServiceKey = 'SYSTEM\CurrentControlSet\Services\blackbox';
  ServiceOwner = 'Recorder';

var
  SetupProblem: String;

function BinDir: String;
begin
  Result := ExpandConstant('{commonpf64}\blackbox\bin');
end;

function ProgramFile: String;
begin
  Result := AddBackslash(BinDir) + '{#AppExe}';
end;

procedure InitializeWizard;
begin
  WizardForm.DirEdit.Text := BinDir;
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := PageID = wpSelectDir;
end;

function ManagedRecorder: Boolean;
var
  Owned: Cardinal;
begin
  Result := RegQueryDWordValue(HKLM64, PathOwnerKey, ServiceOwner, Owned) and (Owned = 1);
end;

function CheckRecorder: String;
var
  Image, Expected: String;
begin
  Result := '';
  Expected := ExpandConstant('{commonpf64}\blackbox\blackbox.exe');
  if RegKeyExists(HKLM64, ServiceKey) then begin
    if not RegQueryStringValue(HKLM64, ServiceKey, 'ImagePath', Image) or
       (CompareText(Trim(Image), '"' + Expected + '" service') <> 0) then
      Result := 'A different service named blackbox is registered. Setup cannot replace it.';
  end else if FileExists(Expected) and not ManagedRecorder then
    Result := 'An unregistered blackbox.exe is in ' + ExtractFileDir(Expected) +
      '. Move it out of the way before installing the recorder.';
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if not PathSame(ExpandConstant('{app}'), BinDir) then
    Result := 'Install blackbox in ' + BinDir + '.'
  else if WizardIsTaskSelected('recorder') or ManagedRecorder then
    Result := CheckRecorder;
  if Result = '' then
    Result := CheckPath(BinDir);
end;

function RunRecorder(const Action: String): String;
var
  Code: Integer;
begin
  Result := '';
  if not Exec(ProgramFile, Action, BinDir, SW_HIDE, ewWaitUntilTerminated, Code) then
    Result := 'Could not run blackbox ' + Action + '. ' + SysErrorMessage(Code)
  else if Code <> 0 then
    Result := 'blackbox ' + Action + ' failed with exit code ' + IntToStr(Code) +
      '. Run the command in an administrator terminal for details.';
end;

function RemoveRecorder: String;
begin
  Result := CheckRecorder;
  if Result <> '' then
    exit;
  if RegKeyExists(HKLM64, ServiceKey) or ManagedRecorder then
    Result := RunRecorder('uninstall');
  if (Result = '') and ManagedRecorder and
     not RegDeleteValue(HKLM64, PathOwnerKey, ServiceOwner) then
    Result := 'Could not clear the recorder installation record.';
end;

function ConfigureRecorder: String;
var
  Selected: Boolean;
begin
  Result := '';
  Selected := WizardIsTaskSelected('recorder');
  if not Selected and not ManagedRecorder then
    exit;
  // The CLI in bin can stop and replace the separate protected service copy.
  Result := RemoveRecorder;
  if (Result <> '') or not Selected then
    exit;
  if not RegWriteDWordValue(HKLM64, PathOwnerKey, ServiceOwner, 1) then begin
    Result := 'Could not record service ownership. Run setup again.';
    exit;
  end;
  Result := RunRecorder('install');
end;

procedure KeepTerminalOpen(const Link: String);
begin
  if FileExists(Link) then
    CreateShellLink(Link, 'Open the blackbox command line', ExpandConstant('{sys}\cmd.exe'),
      '/D /K ""' + ProgramFile + '" & cd /D "%USERPROFILE%""', BinDir, ProgramFile, 0, SW_SHOWNORMAL);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep <> ssPostInstall then
    exit;
  SetupProblem := AddToPath(BinDir);
  if SetupProblem = '' then
    SetupProblem := ConfigureRecorder;
  if SetupProblem <> '' then begin
    Log(SetupProblem);
    SuppressibleMsgBox('The CLI was installed, but setup could not finish.' + #13#10 +
      SetupProblem, mbError, MB_OK, IDOK);
    WizardForm.FinishedLabel.Caption := SetupProblem;
  end;
  if not WizardNoIcons then begin
    KeepTerminalOpen(ExpandConstant('{autoprograms}\{#AppName}.lnk'));
    if WizardIsTaskSelected('desktopicon') then
      KeepTerminalOpen(ExpandConstant('{autodesktop}\{#AppName}.lnk'));
  end;
end;

function GetCustomSetupExitCode: Integer;
begin
  if SetupProblem = '' then
    Result := 0
  else
    Result := 10;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Problem: String;
begin
  if CurUninstallStep <> usUninstall then
    exit;
  Problem := '';
  if ManagedRecorder then
    Problem := RemoveRecorder;
  if Problem = '' then
    Problem := RemoveFromPath(BinDir);
  if Problem <> '' then begin
    Log(Problem);
    SuppressibleMsgBox(Problem, mbError, MB_OK, IDOK);
    Abort;
  end;
  RegDeleteKeyIfEmpty(HKLM64, PathOwnerKey);
end;
