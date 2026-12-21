; Inno Setup script for the DBGateway Windows installer.
;
; Built by .github/workflows/gateway-windows-setup.yml from the signed files of
; the published ZIP, so the installer embeds the Authenticode-signed
; dbgateway.exe and the resulting setup executable is signed as well:
;
;   ISCC.exe /DAppVersion=<version> /DSourceDir=<dir> /DOutputDir=<dir> dbgateway.iss
;
; The service is registered through dbgateway.exe itself (the same code path as
; "dbgateway service install"), never by writing to the registry directly.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "."
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif

#define AppName "DBGateway"
#define AppPublisher "miyako"
#define AppUrl "https://github.com/miyako/4d-plugin-4D-for-ADO"
#define ServiceName "dbgateway"

[Setup]
AppId={{7B0DCC31-2B4B-4C0E-9A24-DB6A7E1F5E10}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppUrl}
AppSupportURL={#AppUrl}/issues
AppUpdatesURL={#AppUrl}/releases
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
LicenseFile={#SourceDir}\LICENSE.txt
OutputDir={#OutputDir}
OutputBaseFilename=DBGateway-{#AppVersion}-windows-x64-setup
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName={#AppName} {#AppVersion}

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Files]
Source: "{#SourceDir}\dbgateway.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\dbgateway.toml.example"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\install-service.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\uninstall-service.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\README.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\SHA256SUMS"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\PACKAGE.json"; DestDir: "{app}"; Flags: ignoreversion

[Tasks]
Name: "service"; Description: "Install and start the DBGateway service"; GroupDescription: "Service:"; Flags: checkedonce

[Run]
; The installer runs elevated (PrivilegesRequired=admin), so the service script
; registers the service with the same rights a manual install would need.
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\install-service.ps1"" -Name {#ServiceName}"; StatusMsg: "Installing the DBGateway service..."; Flags: runhidden waituntilterminated; Tasks: service
Filename: "{app}\README.txt"; Description: "Read the setup notes"; Flags: postinstall shellexec skipifsilent unchecked

[UninstallRun]
; Runs before the files are removed, so the script can still reach dbgateway.exe.
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\uninstall-service.ps1"" -Name {#ServiceName}"; Flags: runhidden waituntilterminated; RunOnceId: "RemoveService"

[Code]
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Command: String;
  ResultCode: Integer;
begin
  Result := '';
  // An existing installation runs the service from {app}\dbgateway.exe, which
  // keeps that file open while Setup replaces it. Stop it first; the [Run] entry
  // registers and starts it again once the files are in place.
  Command := '-NoProfile -ExecutionPolicy Bypass -Command "if (Get-Service {#ServiceName} ' +
    '-ErrorAction SilentlyContinue) { Stop-Service {#ServiceName} -Force; ' +
    '(Get-Service {#ServiceName}).WaitForStatus(''Stopped'', ''00:00:30'') }"';
  if Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'), Command, '',
          SW_HIDE, ewWaitUntilTerminated, ResultCode) then
  begin
    if ResultCode <> 0 then
      Result := 'Cannot stop the running DBGateway service. Stop it and run the setup again.';
  end;
end;
