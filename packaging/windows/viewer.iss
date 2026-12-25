; The installer. build.ps1 calls it with all names from product.json.
; For the current user only, so it needs no administrator.

[Setup]
AppId={{{#AppGuid}}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
AppSupportURL={#AppSource}
VersionInfoVersion={#AppVersion}
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\{#AppExe}
PrivilegesRequired=lowest
; Not the folder of the library, which is {localappdata}\Viewer.
DefaultDirName={userpf}\{#AppName}
DisableProgramGroupPage=yes
DisableWelcomePage=no
WizardStyle=modern
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
MinVersion=10.0
; Setup would close a running program without a question when it is silent. See ProgramRuns.
CloseApplications=no
ChangesAssociations=yes
Compression=lzma2/max
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename={#OutputName}

[Messages]
BeveledLabel=Not for diagnostic use
WelcomeLabel2=This will install [name/ver] for your user account.%n%nNOT FOR DIAGNOSTIC USE. This program is not a medical device. Do not base a diagnosis or a treatment on it.%n%nIt is free software under the GNU Lesser General Public License, version 3, and comes without any warranty. The licence texts and the address of its source code are installed with it.%n%nIt is recommended that you close all other applications before continuing.
ConfirmUninstall=Do you want to remove %1?%n%nYour study library, settings and logs stay on this computer.

[Files]
; Always replaced: Windows would otherwise keep a program file with the same version.
Source: "{#Stage}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{userprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"

[Registry]
; One more entry in "Open with" of .dcm files. The default program stays as it is.
Root: HKCU; Subkey: "Software\Classes\.dcm"; Flags: uninsdeletekeyifempty
Root: HKCU; Subkey: "Software\Classes\.dcm\OpenWithProgids"; ValueType: string; ValueName: "{#ProgId}"; ValueData: ""; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKCU; Subkey: "Software\Classes\{#ProgId}"; ValueType: string; ValueName: ""; ValueData: "DICOM file"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\{#ProgId}\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#AppExe},0"
Root: HKCU; Subkey: "Software\Classes\{#ProgId}\shell\open"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "{#AppName}"
; A program that is running opens the file, and the second one ends.
Root: HKCU; Subkey: "Software\Classes\{#ProgId}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExe}"" ""%1"""

[Run]
Filename: "{app}\{#AppExe}"; Description: "Start {#AppName}"; Flags: nowait postinstall skipifsilent

[Code]
const
  Running = '{#AppName} is running. Close it first; nothing has been changed.';

// Windows lets nobody write to the file of a running program.
function ProgramRuns(): Boolean;
var
  Path: String;
  Stream: TFileStream;
begin
  Path := ExpandConstant('{app}\{#AppExe}');
  Result := False;
  if FileExists(Path) then
    try
      Stream := TFileStream.Create(Path, fmOpenReadWrite or fmShareExclusive);
      Stream.Free;
    except
      Result := True;
    end;
end;

// Asks until the program is closed. False if it is not, or if nobody is there to ask.
function WaitForEnd(Silent: Boolean): Boolean;
begin
  Result := not ProgramRuns();
  while not Result do begin
    if Silent then begin
      Log(Running);
      Exit;
    end;
    if MsgBox(Running, mbError, MB_RETRYCANCEL) <> IDRETRY then
      Exit;
    Result := not ProgramRuns();
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  if not WaitForEnd(WizardSilent()) then
    Result := Running;
end;

// Links that the program has registered when the user wanted that. They have a mark, which is
// the command that Windows starts; see crates/control/src/links.rs. A link stays when its command
// is another one by now, or that of another copy of the program. The names are those of
// crates/control/src/order.rs.
procedure RemoveLink(Scheme: String);
var
  Key, Mark, Command, Ours: String;
begin
  Key := 'Software\Classes\' + Scheme;
  Ours := '"' + ExpandConstant('{app}\{#AppExe}') + '"';
  if not RegQueryStringValue(HKCU, Key, 'ViewerLink', Mark) then
    Exit;
  if CompareText(Copy(Mark, 1, Length(Ours)), Ours) <> 0 then
    Exit;
  // Without a command, registering was cut short.
  if RegQueryStringValue(HKCU, Key + '\shell\open\command', '', Command) then
    if Command <> Mark then
      Exit;
  RegDeleteKeyIncludingSubkeys(HKCU, Key);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if Step = usUninstall then begin
    RemoveLink('dicom-viewer');
    RemoveLink('horos');
    RemoveLink('osirix');
  end;
end;

function InitializeUninstall(): Boolean;
begin
  Result := WaitForEnd(UninstallSilent());
end;
