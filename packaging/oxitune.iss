; Windows installer: iscc /DVersion=0.1.0 /DExe=path\to\oxitune.exe packaging\oxitune.iss
; Per-user install (no admin), so the built-in updater can still replace the executable.

#ifndef Version
  #error Pass /DVersion=x.y.z
#endif
#ifndef Exe
  #define Exe "..\target\release\oxitune.exe"
#endif

[Setup]
AppId={{6B0F3C1E-7A54-4D2B-9C1A-0E8F5A2D7B41}
AppName=Oxitune
AppVersion={#Version}
AppVerName=Oxitune {#Version}
AppPublisher=devyen204
AppPublisherURL=https://oxitune.cv
AppSupportURL=https://github.com/devyen204/oxitune/issues
AppUpdatesURL=https://github.com/devyen204/oxitune/releases
DefaultDirName={autopf}\Oxitune
DefaultGroupName=Oxitune
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile=..\LICENSE
SetupIconFile=oxitune.ico
UninstallDisplayIcon={app}\oxitune.exe
UninstallDisplayName=Oxitune
OutputDir=..\dist
OutputBaseFilename=oxitune-v{#Version}-windows-x64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Exe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\crates\app\assets\LICENSE"; DestDir: "{app}"; DestName: "LICENSE-fonts"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Oxitune"; Filename: "{app}\oxitune.exe"
Name: "{autodesktop}\Oxitune"; Filename: "{app}\oxitune.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\oxitune.exe"; Description: "{cm:LaunchProgram,Oxitune}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Left behind by a self-update (.new only if it failed); settings and playlists in the config folder are kept.
Type: files; Name: "{app}\oxitune.old"
Type: files; Name: "{app}\oxitune.new"
