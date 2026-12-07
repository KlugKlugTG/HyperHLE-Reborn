; Inno Setup script for the HyperHLE Windows installer.
;
; Packages the output of make-windows-bundle.sh plus the documentation that
; the release zip ships. Build it with Inno Setup 6.3 or newer, e.g.:
;
;   cd dev-scripts
;   ./make-windows-bundle.sh ../target/release/HyperHLE.exe
;   ISCC.exe /DAppVersion=v1.2.3 /DAppNumericVersion=1.2.3 hyperhle-installer.iss
;
; HyperHLE reads its resources from, and writes user data (sandbox, options,
; picker settings) to, the current directory. Shortcuts therefore start it
; from the install directory, which has to be writable: by default HyperHLE is
; installed per-user, and an all-users install grants users write access.

#ifndef AppVersion
  #define AppVersion "dev"
#endif
#ifndef AppNumericVersion
  #define AppNumericVersion "0.0.0"
#endif
; Relative paths are resolved against this script's directory.
#ifndef BundleDir
  #define BundleDir "HyperHLE_windows_bundle"
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif

#define AppName "HyperHLE"
#define AppExeName "HyperHLE.exe"

[Setup]
; Never change AppId: it is how upgrades find an existing install.
AppId={{240E0CC4-02F5-4DEB-A0F8-902393AEB609}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=HyperHLE Reborn contributors
AppPublisherURL=https://github.com/KlugKlugTG/HyperHLE-Reborn
AppSupportURL=https://github.com/KlugKlugTG/HyperHLE-Reborn/issues
AppUpdatesURL=https://github.com/KlugKlugTG/HyperHLE-Reborn/releases
VersionInfoVersion={#AppNumericVersion}
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\res\icon.ico
UninstallDisplayIcon={app}\{#AppExeName}
OutputDir={#OutputDir}
OutputBaseFilename=HyperHLE_Windows_x86_64_Setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

; Remove files from the old 'touchHLE_' layout on upgrade, so an install
; that was created by an older HyperHLE (or the original touchHLE) does not
; keep stale copies of the emulator and its bundled resources around.
[InstallDelete]
Type: files; Name: "{app}\touchHLE.exe"
Type: files; Name: "{app}\touchHLE_default_options.txt"
Type: files; Name: "{app}\touchHLE_wallpaper.png"
Type: filesandordirs; Name: "{app}\touchHLE_dylibs"
Type: filesandordirs; Name: "{app}\touchHLE_fonts"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Dirs]
Name: "{app}"; Permissions: users-modify; Check: IsAdminInstallMode
Name: "{app}\HyperHLE_apps"

[Files]
Source: "{#BundleDir}\{#AppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BundleDir}\HyperHLE_dylibs\*"; DestDir: "{app}\HyperHLE_dylibs"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#BundleDir}\HyperHLE_fonts\*"; DestDir: "{app}\HyperHLE_fonts"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#BundleDir}\HyperHLE_default_options.txt"; DestDir: "{app}"; Flags: ignoreversion
; The bundled default wallpaper is an overwritable asset of the app; the
; user's own wallpaper (HyperHLE_wallpaper.png) is created on first launch
; and never ships with the installer.
Source: "{#BundleDir}\HyperHLE_default_wallpaper.png"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\HyperHLE_apps\README.txt"; DestDir: "{app}\HyperHLE_apps"; Flags: ignoreversion
Source: "..\OPTIONS_HELP.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "gpl-3.0.txt"; DestDir: "{app}"; DestName: "COPYING.txt"; Flags: ignoreversion

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"
Name: "{group}\{#AppName} apps folder"; Filename: "{app}\HyperHLE_apps"
Name: "{group}\{cm:UninstallProgram,{#AppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent
