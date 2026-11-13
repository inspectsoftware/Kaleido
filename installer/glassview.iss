; Builds installers\Glassview-<version>-setup.exe from the release build.
;
;   cargo build --release -p prototype-ui
;   "%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe" installer\glassview.iss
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
AppName=Glassview
AppVersion={#AppVersion}
AppPublisher=Glassview
DefaultDirName={autopf}\Glassview
DisableProgramGroupPage=yes
; Installs for the current user, so there is no administrator prompt.
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\installers
OutputBaseFilename=Glassview-{#AppVersion}-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\Glassview.exe

[Files]
; Until the real app crate exists, the installer ships the UI prototype.
Source: "..\target\release\prototype-ui.exe"; DestDir: "{app}"; DestName: "Glassview.exe"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Glassview"; Filename: "{app}\Glassview.exe"

[Run]
Filename: "{app}\Glassview.exe"; Description: "{cm:LaunchProgram,Glassview}"; Flags: nowait postinstall skipifsilent
