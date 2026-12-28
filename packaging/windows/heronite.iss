; Heronite's Windows installer (Inno Setup 6), built by scripts/windows/package.ps1:
;   ISCC /DAppVersion=X.Y.Z [/DAppArch=aarch64] [/DBinDir=...] [/DOutputDir=...] heronite.iss
;
; Per user, no administrator rights: %LOCALAPPDATA%\Programs\Heronite, a Start
; menu shortcut, an optional desktop shortcut and an uninstaller. An installed
; copy is marked by {app}\package-format ("windows-installer"); it never has a
; portable.txt (that would make it keep its data in its own folder).
;
; The app updates itself by running the new setup with
;   /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCANCEL /WAITPID=<pid> /RELAUNCH=1
; /WAITPID=<pid>  waits (60 s at most) for that process (the running app) to
;                 exit before any file is replaced.
; /RELAUNCH=1     starts the installed Heronite after a silent install;
;                 without it a silent install starts nothing.
; Interactive installs offer the usual "Launch Heronite" checkbox instead.
;
; Uninstalling removes the program, its shortcuts and the registry entries
; Heronite writes for itself (the "Heronite" value of the user's Run key and
; HKCU\Software\Classes\heronite). The library and settings
; (%APPDATA%\heronite, %LOCALAPPDATA%\heronite) stay, unless the user answers
; Yes when an interactive uninstall asks; a silent uninstall never deletes them.

; This file is UTF-8 without a BOM (the translations): Inno Setup reads that
; since 6.3, older versions would garble the accented letters.
#if Ver < EncodeVer(6, 3, 0)
  #error Inno Setup 6.3 or later is needed to compile this script
#endif
#ifndef AppVersion
  #error Pass the version: ISCC /DAppVersion=X.Y.Z heronite.iss
#endif
#ifndef AppArch
  #define AppArch "x86_64"
#endif
#ifndef BinDir
  #define BinDir "..\..\target\release"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif

#define AppExe "heronite-rs.exe"
#define AppUrl "https://github.com/RafaelGoulartB/Heronite"

[Setup]
; Never change the AppId: Windows and Setup find the installed copy by it.
AppId={{104041C7-B50B-4E70-8560-A6CFF660777E}
AppName=Heronite
AppVersion={#AppVersion}
AppVerName=Heronite {#AppVersion}
AppPublisher=Heronite
AppPublisherURL=https://heronite.app
AppSupportURL={#AppUrl}/issues
AppUpdatesURL={#AppUrl}/releases
AppCopyright=GPL-3.0-only
VersionInfoVersion={#AppVersion}
#ifdef SignPathProduct
VersionInfoProductName={#SignPathProduct}
VersionInfoProductTextVersion={#SignPathTextVersion}
#else
VersionInfoProductName=Heronite
#endif
VersionInfoProductVersion={#AppVersion}
VersionInfoDescription=Heronite Setup
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Heronite
DisableDirPage=auto
DisableProgramGroupPage=yes
#if AppArch == "aarch64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
MinVersion=10.0.22000
#elif AppArch == "x86_64"
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
#else
  #error Unsupported AppArch
#endif
OutputDir={#OutputDir}
OutputBaseFilename=Heronite-Setup-{#AppArch}
SetupIconFile=heronite.ico
UninstallDisplayName=Heronite
UninstallDisplayIcon={app}\{#AppExe}
WizardStyle=modern
Compression=lzma2/ultra64
LZMAUseSeparateProcess=yes
LZMADictionarySize=65536
LZMANumFastBytes=273
SolidCompression=yes
; A running Heronite is closed (Restart Manager) before its files are
; replaced; the "Launch Heronite" checkbox or /RELAUNCH=1 starts it again.
CloseApplications=yes
RestartApplications=no
; Every run writes "Setup Log <date> #<n>.txt" to the user's %TEMP%
; (/LOG="file" picks the name).
SetupLogging=yes
; Two setups at once (two update attempts) would fight over the files.
SetupMutex=HeroniteSetup
; Inno's defaults, written out because updates rely on them: an interactive
; setup asks for the language, and an update (also the app's silent one,
; which passes no /LANG) keeps the one chosen at install.
UsePreviousLanguage=yes
ShowLanguageDialog=yes
#ifdef Sign
; package.ps1 defines the "heronite" sign tool (ISCC /Sheronite=...) when a
; code signing certificate is configured; Setup and the uninstaller are then
; signed like heronite-rs.exe, heronite-epic-login.exe and heronite-ext-host.exe.
SignTool=heronite
SignedUninstaller=yes
#elif defined(SignPathUninstallerDir)
; Without a SignTool the first pass writes the uninstaller here and stops.
; The second pass consumes the signed file under its original name.
SignedUninstaller=yes
SignedUninstallerDir={#SignPathUninstallerDir}
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "german"; MessagesFile: "compiler:Languages\German.isl"
Name: "french"; MessagesFile: "compiler:Languages\French.isl"

[CustomMessages]
english.DeleteUserData=Also delete your Heronite library, settings and cache?%n%n%1%n%2%n%nGames you installed are not in these folders and stay where they are. Choose No to keep everything for a later install.
english.PortableFolder=This folder holds a portable copy of Heronite (portable.txt). Choose another folder, or delete portable.txt to turn that copy into an installed one.
english.CloseRunning=Heronite is running. Close it and continue uninstalling?
english.ShortcutComment=Every game you own, in one launcher
brazilianportuguese.DeleteUserData=Excluir também sua biblioteca, configurações e cache do Heronite?%n%n%1%n%2%n%nOs jogos que você instalou não ficam nessas pastas e continuarão onde estão. Escolha Não para manter tudo para uma instalação futura.
brazilianportuguese.PortableFolder=Esta pasta contém uma cópia portátil do Heronite (portable.txt). Escolha outra pasta ou exclua portable.txt para transformar essa cópia em uma instalação.
brazilianportuguese.CloseRunning=O Heronite está em execução. Deseja fechá-lo e continuar a desinstalação?
brazilianportuguese.ShortcutComment=Todos os seus jogos em um só launcher
spanish.DeleteUserData=¿Quieres eliminar también tu biblioteca, configuración y caché de Heronite?%n%n%1%n%2%n%nLos juegos que has instalado no están en estas carpetas y permanecerán donde están. Elige No para conservarlo todo para una instalación futura.
spanish.PortableFolder=Esta carpeta contiene una copia portátil de Heronite (portable.txt). Elige otra carpeta o elimina portable.txt para convertir esa copia en una instalación.
spanish.CloseRunning=Heronite se está ejecutando. ¿Quieres cerrarlo y continuar con la desinstalación?
spanish.ShortcutComment=Todos tus juegos en un solo lanzador
german.DeleteUserData=Auch deine Heronite-Bibliothek, Einstellungen und den Cache löschen?%n%n%1%n%2%n%nDeine installierten Spiele befinden sich nicht in diesen Ordnern und bleiben erhalten. Wähle Nein, um alles für eine spätere Installation zu behalten.
german.PortableFolder=Dieser Ordner enthält eine portable Kopie von Heronite (portable.txt). Wähle einen anderen Ordner oder lösche portable.txt, um diese Kopie in eine installierte Version umzuwandeln.
german.CloseRunning=Heronite wird ausgeführt. Möchtest du es schließen und mit der Deinstallation fortfahren?
german.ShortcutComment=Alle deine Spiele in einem Launcher

french.DeleteUserData=Supprimer aussi votre bibliothèque, vos paramètres et le cache de Heronite ?%n%n%1%n%2%n%nVos jeux installés ne sont pas dans ces dossiers et resteront à leur emplacement actuel. Choisissez Non pour tout conserver en vue d’une installation ultérieure.
french.PortableFolder=Ce dossier contient une copie portable de Heronite (portable.txt). Choisissez un autre dossier ou supprimez portable.txt pour convertir cette copie en version installée.
french.CloseRunning=Heronite est en cours d’exécution. Le fermer et poursuivre la désinstallation ?
french.ShortcutComment=Tous vos jeux dans un seul launcher

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#BinDir}\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
; The stores' login window, in a subfolder so heronite-rs.exe is the only
; program at the top (the app looks for it there).
Source: "{#BinDir}\heronite-epic-login.exe"; DestDir: "{app}\helpers"; Flags: ignoreversion
; The extension host, which runs general extensions; also looked for there.
Source: "{#BinDir}\heronite-ext-host.exe"; DestDir: "{app}\helpers"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "package-format"; DestDir: "{app}"; Flags: ignoreversion

[InstallDelete]
; Where older versions put the login window.
Type: files; Name: "{app}\heronite-epic-login.exe"

[Icons]
Name: "{autoprograms}\Heronite"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"; Comment: "{cm:ShortcutComment}"
Name: "{autodesktop}\Heronite"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"; Comment: "{cm:ShortcutComment}"; Tasks: desktopicon

[Registry]
; Written by the app itself (system/autostart.rs, system/protocol.rs,
; system/notify.rs), not by Setup: dontcreatekey only makes the uninstaller
; delete them.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueName: "Heronite"; Flags: dontcreatekey uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\heronite"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\app.heronite.Heronite"; Flags: dontcreatekey uninsdeletekey

[Run]
Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"; Description: "{cm:LaunchProgram,Heronite}"; Flags: nowait postinstall; Check: ShouldLaunch

[Code]
const
  SYNCHRONIZE = $00100000;
  WAIT_OBJECT_0 = 0;
  WAITPID_TIMEOUT_MS = 60000;

function OpenProcess(DesiredAccess: DWORD; InheritHandle: BOOL; ProcessId: DWORD): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function WaitForSingleObject(Handle: THandle; Milliseconds: DWORD): DWORD;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall';

{ Waits up to TimeoutMs for process Pid to exit. True when it has exited (or
  was already gone). }
function WaitForProcess(Pid: DWORD; TimeoutMs: DWORD): Boolean;
var
  Handle: THandle;
begin
  Handle := OpenProcess(SYNCHRONIZE, False, Pid);
  if Handle = 0 then begin
    Log(Format('Process %d is not running', [Pid]));
    Result := True;
    exit;
  end;
  Result := WaitForSingleObject(Handle, TimeoutMs) = WAIT_OBJECT_0;
  CloseHandle(Handle);
end;

{ /WAITPID=<pid>: the app that started this update exits first, so its
  files can be replaced. After the timeout Setup goes on: Restart Manager
  (CloseApplications) closes it if it still holds the files. }
function InitializeSetup(): Boolean;
var
  Pid: Integer;
begin
  Result := True;
  Pid := StrToIntDef(ExpandConstant('{param:WAITPID|0}'), 0);
  if Pid > 0 then begin
    Log(Format('Waiting for process %d to exit', [Pid]));
    if WaitForProcess(Pid, WAITPID_TIMEOUT_MS) then
      Log(Format('Process %d has exited', [Pid]))
    else
      Log(Format('Process %d still runs after %d ms; going on', [Pid, WAITPID_TIMEOUT_MS]));
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if FileExists(ExpandConstant('{app}\portable.txt')) then
    Result := CustomMessage('PortableFolder');
end;

{ Interactive installs: the "Launch Heronite" checkbox. Silent installs:
  only with /RELAUNCH=1 (the app's own updates). }
function ShouldLaunch(): Boolean;
begin
  Result := (not WizardSilent()) or (ExpandConstant('{param:RELAUNCH|0}') = '1');
end;

{ The process ids of the Heronite started from this installation (other
  copies, like a portable one, are left alone). }
function RunningCopies(): TArrayOfInteger;
var
  Locator, Service, Procs, Proc: Variant;
  Exe, Path: String;
  I, N: Integer;
begin
  SetArrayLength(Result, 0);
  Exe := Lowercase(ExpandConstant('{app}\{#AppExe}'));
  try
    Locator := CreateOleObject('WbemScripting.SWbemLocator');
    Service := Locator.ConnectServer('.', 'root\CIMV2');
    Procs := Service.ExecQuery('SELECT ProcessId, ExecutablePath FROM Win32_Process WHERE Name = ''{#AppExe}''');
    N := 0;
    for I := 0 to Procs.Count - 1 do begin
      Proc := Procs.ItemIndex(I);
      if VarIsNull(Proc.ExecutablePath) then
        continue;
      Path := Proc.ExecutablePath;
      if Lowercase(Path) = Exe then begin
        SetArrayLength(Result, N + 1);
        Result[N] := Proc.ProcessId;
        N := N + 1;
      end;
    end;
  except
    Log('Listing running copies failed: ' + GetExceptionMessage);
  end;
end;

{ Asks each copy to quit like a plain taskkill does (WM_CLOSE: Heronite
  saves and exits, even from the tray), then ends the ones still running
  after 10 s. }
procedure CloseCopies(Pids: TArrayOfInteger);
var
  I, Code: Integer;
begin
  for I := 0 to GetArrayLength(Pids) - 1 do begin
    Log(Format('Asking Heronite (process %d) to quit', [Pids[I]]));
    Exec(ExpandConstant('{sys}\taskkill.exe'), Format('/PID %d', [Pids[I]]), '', SW_HIDE, ewWaitUntilTerminated, Code);
  end;
  for I := 0 to GetArrayLength(Pids) - 1 do
    if not WaitForProcess(Pids[I], 10000) then begin
      Log(Format('Process %d did not quit; ending it', [Pids[I]]));
      Exec(ExpandConstant('{sys}\taskkill.exe'), Format('/F /PID %d', [Pids[I]]), '', SW_HIDE, ewWaitUntilTerminated, Code);
      WaitForProcess(Pids[I], 5000);
    end;
end;

{ The uninstaller has no Restart Manager step: a running Heronite would keep
  its program file. }
function InitializeUninstall(): Boolean;
var
  Pids: TArrayOfInteger;
begin
  Result := True;
  Pids := RunningCopies();
  if GetArrayLength(Pids) = 0 then
    exit;
  if not UninstallSilent() then
    if MsgBox(CustomMessage('CloseRunning'), mbConfirmation, MB_OKCANCEL) <> IDOK then begin
      Result := False;
      exit;
    end;
  CloseCopies(Pids);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Roaming, Local: String;
begin
  if (CurUninstallStep <> usPostUninstall) or UninstallSilent() then
    exit;
  Roaming := ExpandConstant('{userappdata}\heronite');
  Local := ExpandConstant('{localappdata}\heronite');
  if not DirExists(Roaming) and not DirExists(Local) then
    exit;
  if MsgBox(FmtMessage(CustomMessage('DeleteUserData'), [Roaming, Local]), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then begin
    DelTree(Roaming, True, True, True);
    DelTree(Local, True, True, True);
  end;
end;
