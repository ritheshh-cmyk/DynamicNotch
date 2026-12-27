#ifndef Arch
  #define Arch "x64"
#endif
#ifndef AppVersion
  #define AppVersion "0.7.0"
#endif
[Setup]
#ifdef SmokeTest
AppId=DynamicNotch.IsolatedInstallerTest
CreateUninstallRegKey=no
CloseApplications=no
#else
AppId=DynamicNotch.ritheshh
CloseApplications=yes
#endif
AppName=DynamicNotch
AppVersion={#AppVersion}
VersionInfoVersion={#AppVersion}
VersionInfoProductName=DynamicNotch
VersionInfoProductVersion={#AppVersion}
DefaultDirName={localappdata}\Programs\DynamicNotch
PrivilegesRequired=lowest
#if Arch == "arm64"
ArchitecturesAllowed=arm64
#else
ArchitecturesAllowed=x64compatible
#endif
DisableProgramGroupPage=yes
DisableWelcomePage=yes
DisableReadyPage=yes
DisableDirPage=yes
DisableFinishedPage=yes
OutputDir=..\dist
OutputBaseFilename=DynamicNotch-Setup-{#Arch}
Compression=lzma2
SolidCompression=yes
UninstallDisplayIcon={app}\dynamic-notch.exe
RestartApplications=no
WizardStyle=modern
#ifdef SignedBuild
SignTool=notch
SignedUninstaller=yes
#endif
[Files]
Source: "..\dist\DynamicNotch-windows-{#Arch}\dynamic-notch.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\.env.example"; DestDir: "{app}"; Flags: ignoreversion
#ifndef SmokeTest
[Icons]
Name: "{userprograms}\DynamicNotch"; Filename: "{app}\dynamic-notch.exe"
[Run]
Filename: "{app}\dynamic-notch.exe"; Flags: nowait skipifsilent
[Code]
procedure CurStepChanged(CurStep: TSetupStep);
var Value, Key: String;
begin
  Key := 'Software\Microsoft\Windows\CurrentVersion\Run';
  if CurStep = ssPostInstall then
    if RegQueryStringValue(HKCU, Key, 'DynamicNotch', Value) then
      if CompareText(ExtractFileName(RemoveQuotes(Value)), 'dynamic-notch.exe') = 0 then
        RegWriteStringValue(HKCU, Key, 'DynamicNotch', AddQuotes(ExpandConstant('{app}\dynamic-notch.exe')));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var Value: String;
begin
  if CurUninstallStep = usUninstall then
    if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'DynamicNotch', Value) then
      if CompareText(RemoveQuotes(Value), ExpandConstant('{app}\dynamic-notch.exe')) = 0 then
        RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'DynamicNotch');
end;
#endif
