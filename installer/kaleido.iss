; Builds %USERPROFILE%\Downloads\Kaleido-<version>-setup.exe from the release build.
; It is compiled with ISCC.exe from Inno Setup 6. tools\release.ps1 runs these steps;
; by hand they are:
;
;   cargo build --release -p kaleido
;   powershell -ExecutionPolicy Bypass -File tools\third-party-notices.ps1
;   ISCC.exe installer\kaleido.iss
;
; The version is read from [workspace.package] in Cargo.toml, so that file is the
; only place it is written.

#define AppVersion ReadIni(SourcePath + "..\Cargo.toml", "workspace.package", "version", "")
#if AppVersion == ""
  #error No version under [workspace.package] in Cargo.toml
#endif

[Setup]
; Never change AppId: it is how a new installer finds and replaces the old install.
AppId={{61153D10-6CA5-4898-A245-204B50D515D6}
AppName=Kaleido
AppVersion={#AppVersion}
AppPublisher=Kaleido Suite
DefaultDirName={autopf}\Kaleido
; Before 0.25 Kaleido was Glassview, in {autopf}\Glassview: an update moves it here.
UsePreviousAppDir=no
DisableProgramGroupPage=yes
; Installs for the current user, so there is no administrator prompt.
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#GetEnv('USERPROFILE')}\Downloads
OutputBaseFilename=Kaleido-{#AppVersion}-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\crates\app\assets\icon.ico
UninstallDisplayIcon={app}\Kaleido.exe

[Files]
Source: "..\target\release\kaleido.exe"; DestDir: "{app}"; DestName: "Kaleido.exe"; Flags: ignoreversion
Source: "third-party\THIRD_PARTY_NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion

; What a Glassview install left. Setup closes Glassview first if it is running.
[InstallDelete]
Type: files; Name: "{autopf}\Glassview\Glassview.exe"
Type: files; Name: "{autopf}\Glassview\unins000.exe"
Type: files; Name: "{autopf}\Glassview\unins000.dat"
Type: dirifempty; Name: "{autopf}\Glassview"
Type: files; Name: "{autoprograms}\Glassview.lnk"

[Icons]
Name: "{autoprograms}\Kaleido"; Filename: "{app}\Kaleido.exe"

[Run]
Filename: "{app}\Kaleido.exe"; Description: "{cm:LaunchProgram,Kaleido}"; Flags: nowait postinstall skipifsilent
