; Xlite Player per-user installer (Inno Setup 6)
#ifndef MyAppVersion
  #define MyAppVersion "1.0.0"
#endif

[Setup]
AppId={{B1095017-4756-4B96-A843-43643B438D30}
AppName=Xlite Player
AppVersion={#MyAppVersion}
AppPublisher=Xlite Player
DefaultDirName={localappdata}\Programs\Xlite Player
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=yes
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\native\assets\icon.ico
UninstallDisplayIcon={app}\Xlite Player.exe
OutputDir=..\dist
OutputBaseFilename=Xlite-Player-Setup-{#MyAppVersion}
ArchiveExtraction=full

[Types]
Name: "full"; Description: "Full installation"

[Components]
Name: "player"; Description: "Xlite Player"; Types: full; Flags: fixed
Name: "libmpv"; Description: "libmpv (video playback)"; Types: full; Flags: fixed
Name: "ytdlp"; Description: "yt-dlp (YouTube)"; Types: full; Flags: fixed
Name: "deno"; Description: "Deno (needed by yt-dlp)"; Types: full; Flags: fixed

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Additional icons:"; Flags: unchecked

[Files]
Source: "..\dist\stage\Xlite Player.exe"; DestDir: "{app}"; Components: player
Source: "..\dist\stage\libmpv-2.dll"; DestDir: "{app}"; Components: libmpv
Source: "..\dist\stage\README.md"; DestDir: "{app}"; Flags: isreadme
Source: "..\dist\stage\LICENSE"; DestDir: "{app}"
Source: "..\dist\stage\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"
Source: "..\dist\stage\LICENSES\*"; DestDir: "{app}\LICENSES"; Flags: recursesubdirs createallsubdirs
; Required add-ons: downloaded and checksum-verified by PrepareToInstall.
; Existing tools are kept on upgrade (Check skips the file and the download).
Source: "{tmp}\yt-dlp.exe"; DestDir: "{app}\tools"; Components: ytdlp; Flags: external ignoreversion; Check: NeedYtdlp
Source: "{tmp}\deno-x86_64-pc-windows-msvc.zip"; DestDir: "{app}\tools"; Components: deno; Flags: external extractarchive recursesubdirs ignoreversion; Check: NeedDeno

[Dirs]
Name: "{app}\tools"; Flags: uninsalwaysuninstall

[Icons]
Name: "{autoprograms}\Xlite Player"; Filename: "{app}\Xlite Player.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\Xlite Player"; Filename: "{app}\Xlite Player.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\Xlite Player.exe"; Description: "Launch Xlite Player"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: filesandordirs; Name: "{app}\tools"

[Code]
const
  YtDlpUrl = 'https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.12/yt-dlp.exe';
  YtDlpSha256 = '4ecf269cf8d492df9a1e5c8b52658a2b531bb18cb7739045229707fa3d8c76b6';
  DenoUrl = 'https://github.com/denoland/deno/releases/download/v2.9.10/deno-x86_64-pc-windows-msvc.zip';
  DenoSha256 = 'a450f28de01bcad49005eb4a1963883e871c19a0a1f642292882e5d079f3482d';

var
  DownloadPage: TDownloadWizardPage;

function NeedYtdlp: Boolean;
begin
  Result := not FileExists(ExpandConstant('{app}\tools\yt-dlp.exe'));
end;

function NeedDeno: Boolean;
begin
  Result := not FileExists(ExpandConstant('{app}\tools\deno.exe'));
end;

procedure InitializeWizard;
begin
  DownloadPage := CreateDownloadPage(SetupMessage(msgWizardPreparing), SetupMessage(msgPreparingDesc), nil);
  DownloadPage.ShowBaseNameInsteadOfUrl := True;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Error: String;
  Done: Boolean;
begin
  Result := '';
  if (not NeedYtdlp) and (not NeedDeno) then
    Exit;

  DownloadPage.Clear;
  if NeedYtdlp then
    DownloadPage.Add(YtDlpUrl, 'yt-dlp.exe', YtDlpSha256);
  if NeedDeno then
    DownloadPage.Add(DenoUrl, 'deno-x86_64-pc-windows-msvc.zip', DenoSha256);

  DownloadPage.Show;
  try
    Done := False;
    while not Done do
    begin
      try
        DownloadPage.Download;
        Done := True;
      except
        if DownloadPage.AbortedByUser then
        begin
          Result := 'Setup was cancelled.';
          Done := True;
        end
        else
        begin
          Error := Format('%s: %s', [DownloadPage.LastBaseNameOrUrl, GetExceptionMessage]);
          Log('Download/verify error: ' + Error);
          if SuppressibleMsgBox('Could not download or verify a required component:' + #13#10 +
               Error + #13#10#13#10 + 'Retry the download, or cancel Setup?',
               mbError, MB_RETRYCANCEL, IDCANCEL) <> IDRETRY then
          begin
            Result := 'Setup was cancelled because required components could not be downloaded.';
            Done := True;
          end
          else
          begin
            DeleteFile(ExpandConstant('{tmp}\yt-dlp.exe'));
            DeleteFile(ExpandConstant('{tmp}\deno-x86_64-pc-windows-msvc.zip'));
          end;
        end;
      end;
    end;
  finally
    DownloadPage.Hide;
  end;
end;
