; ConvertForm: one executable, installed for the current user (no administrator rights), so the app can update itself
; silently. Settings live in %LOCALAPPDATA%\ConvertForm and survive updates and uninstalls.
#define AppName "ConvertForm"
#define ExeName "ConvertForm.exe"
#ifndef AppVersion
#define AppVersion "0.0.0.0"
#endif
#ifndef SourceExe
#define SourceExe "..\target\release\ConvertForm.exe"
#endif
#ifndef OutputDir
#define OutputDir "..\artifacts"
#endif

[Setup]
AppId={{3BF6C435-4BCF-4065-89BF-3FD05C44265B}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=rockenrooster
AppPublisherURL=https://github.com/rockenrooster/ConvertForm
AppSupportURL=https://github.com/rockenrooster/ConvertForm/issues
AppUpdatesURL=https://github.com/rockenrooster/ConvertForm/releases
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
DisableDirPage=auto
OutputDir={#OutputDir}
OutputBaseFilename=ConvertForm-Setup
SetupIconFile=..\crates\cf-app\assets\ConvertForm.ico
UninstallDisplayIcon={app}\{#ExeName}
LicenseFile=..\LICENSE
Compression=lzma2/ultra64
SolidCompression=yes
LZMANumBlockThreads=8
WizardStyle=modern
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=yes
CloseApplicationsFilter={#ExeName}
RestartApplications=no
VersionInfoVersion={#AppVersion}
VersionInfoCompany=rockenrooster
VersionInfoDescription={#AppName} Setup
VersionInfoProductName={#AppName}
VersionInfoProductVersion={#AppVersion}

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: checkedonce
Name: "sendto"; Description: "Add ConvertForm to the ""Send to"" menu (right-click files, Send to, ConvertForm)"; GroupDescription: "Shortcuts:"; Flags: checkedonce

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\THIRD-PARTY-NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#ExeName}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#ExeName}"; Tasks: desktopicon
Name: "{usersendto}\{#AppName}"; Filename: "{app}\{#ExeName}"; Tasks: sendto

[Run]
Filename: "{app}\{#ExeName}"; Description: "Start {#AppName}"; Flags: nowait postinstall skipifsilent
; A silent install is an update the app started: open it again when done.
Filename: "{app}\{#ExeName}"; Flags: nowait skipifnotsilent
