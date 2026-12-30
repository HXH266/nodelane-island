[Setup]
AppId=NodeLane.Island
AppName=NodeLane Island
AppVersion={#Version}
AppPublisher=NodeLane
AppPublisherURL=https://island.nodelane.net/
AppUpdatesURL=https://island.nodelane.net/
VersionInfoVersion={#Version}
VersionInfoProductVersion={#Version}
VersionInfoTextVersion={#Version}
VersionInfoProductTextVersion={#Version}
AppMutex=Local\Island.SingleInstance.Mutex
MinVersion=10.0.19045
ArchitecturesAllowed=x64os and not arm64
ArchitecturesInstallIn64BitMode=x64os
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\NodeLane Island
DisableProgramGroupPage=yes
DisableDirPage=auto
DirExistsWarning=no
AllowUNCPath=no
AllowNetworkDrive=no
SetupIconFile=..\crates\island\island.ico
UninstallDisplayIcon={app}\island.exe
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
RestartApplications=no
ChangesAssociations=yes

[Languages]
Name: "zh"; MessagesFile: "{#Chinese}"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Messages]
zh.SetupAppRunningError=请先在系统托盘退出 %1，再点击“确定”继续安装。
zh.UninstallAppRunningError=请先在系统托盘退出 %1，再点击“确定”继续卸载。
zh.ConfirmUninstall=确定要卸载 %1 吗？
en.ConfirmUninstall=Uninstall %1?
zh.UninstalledAll=已移除 %1 的程序文件。
en.UninstalledAll=The %1 program files have been removed.

[CustomMessages]
#define Product SetupSetting("AppName")
zh.PluginType={#Product} 插件包
en.PluginType={#Product} Plugin
zh.BadDir=请选择与 {#Product} 用户数据分开的本机空目录，不要使用目录联接。升级只能覆盖原安装；要更换位置，请先保留数据卸载。
en.BadDir=Choose an empty local folder separate from {#Product} data. Avoid junctions. Upgrades require the original installation. To move, uninstall first and keep your data.
zh.NotCurrent=无法确认这是当前用户安装的 {#Product}。请检查安装记录与目录路径，避免从旧副本或目录联接卸载。
en.NotCurrent=Cannot verify this user's {#Product} installation. Check the registered path and avoid uninstalling from an old copy or a junction.
zh.RunFailed=无法移除 {#Product} 的登录启动项，请在 Windows 中检查启动应用。
en.RunFailed=Unable to remove {#Product}'s startup entry. Check Startup apps in Windows.
zh.DataTitle=卸载 {#Product}
en.DataTitle=Uninstall {#Product}
zh.DataPrompt=默认保留当前用户的 {#Product} 数据
en.DataPrompt=Keep this user's {#Product} data by default
zh.DataDetail=勾选后会永久删除本用户所有副本共享的设置、受管插件、插件数据、日志、缓存、运行状态、下载的更新及插件账号凭据。此操作无法撤销。
en.DataDetail=Checking the box permanently deletes settings, managed plugins, plugin data, logs, caches, runtime state, downloaded updates and plugin credentials shared by all copies for this user. This cannot be undone.
zh.ClearData=同时清空所有 {#Product} 用户数据
en.ClearData=Also delete all {#Product} user data
zh.DataFailed=未能清空全部数据。请检查 {#Product} 数据目录是否有链接、占用或权限限制，并检查 Windows 凭据管理器中的插件凭据。
en.DataFailed=Some data could not be removed. Check the {#Product} data folders for links, open files or access restrictions, and review plugin credentials in Windows Credential Manager.

[InstallDelete]
; 覆盖安装也丢弃旧版尚未消费的首启标记，只删除空目录。
Type: dirifempty; Name: "{app}\.island-welcome"

[Dirs]
Name: "{app}\.island-welcome"; Check: FirstInstall

[Files]
Source: "{#Payload}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: checkedonce; Check: OfferDesktopIcon

[Icons]
Name: "{autoprograms}\{#Product}"; Filename: "{app}\island.exe"
Name: "{autodesktop}\{#Product}"; Filename: "{app}\island.exe"; Tasks: desktopicon

[Registry]
; 只在全新安装时补空缺的自启项。卸载时仍按完整命令核对归属。
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "{#Product}"; ValueData: """{app}\island.exe"""; Flags: createvalueifdoesntexist; Check: DefaultAutostart
; 仅补空缺的默认关联；Windows 中已选定的打开方式优先。
Root: HKCU; Subkey: "Software\Classes\.island"; ValueType: string; ValueData: "NodeLane.Island.Plugin"; Flags: createvalueifdoesntexist uninsdeletekeyifempty
Root: HKCU; Subkey: "Software\Classes\.island\OpenWithProgids"; ValueType: string; ValueName: "NodeLane.Island.Plugin"; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKCU; Subkey: "Software\Classes\NodeLane.Island.Plugin"; ValueType: string; ValueData: "{cm:PluginType}"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\NodeLane.Island.Plugin\DefaultIcon"; ValueType: string; ValueData: """{app}\island.exe"",0"
Root: HKCU; Subkey: "Software\Classes\NodeLane.Island.Plugin\shell\open\command"; ValueType: string; ValueData: """{app}\island.exe"" ""%1"""

[Run]
Filename: "{app}\island.exe"; Description: "{cm:LaunchProgram,{#Product}}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\island.exe"; Flags: nowait; Check: RestartAfterUpdate

[Code]
const
  AppKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#SetupSetting("AppId")}_is1';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  RunValue = '{#SetupSetting("AppName")}';
  Roaming = '{userappdata}\Island';
  LocalData = '{localappdata}\Island';
  ReparsePoint = $400;
  GenericCredential = 1;
  NotFound = 1168;
  WaitTimeout = $102;

var
  ClearData: Boolean;

procedure Warn(Key: String; Silent: Boolean);
begin
  Log(CustomMessage(Key));
  if not Silent then MsgBox(CustomMessage(Key), mbError, MB_OK);
end;

function IsEmptyDirectory(Path: String): Integer;
  external 'PathIsDirectoryEmptyW@shlwapi.dll stdcall setuponly';
function VolumeName(Drive, Buffer: String; Size: Cardinal): Integer;
  external 'GetVolumeNameForVolumeMountPointW@kernel32.dll stdcall';
function GetFileAttributes(Path: String): Integer;
  external 'GetFileAttributesW@kernel32.dll stdcall';

{ 同一卷可有多个盘符。按卷比较路径，不接受 SUBST 指向的子目录。 }
function VolumePath(Path: String): String;
var
  Volume: String;
begin
  Result := '';
  SetLength(Volume, 50);
  if (Copy(Path, 2, 2) <> ':\') or (VolumeName(Copy(Path, 1, 3), Volume, Length(Volume)) = 0) then Exit;
  Result := Copy(Volume, 1, Pos(#0, Volume) - 1) + Copy(Path, 4, Length(Path)) + '\';
end;

{ 检查到盘符为止；DelTree 不跟随内部联接，但无法防止祖先目录把路径导到别处。 }
function PlainDirectory(Path: String): Boolean;
var
  Attr, Err: Integer;
  Info: TFindRec;
begin
  Result := False;
  if VolumePath(Path) = '' then Exit;
  while Length(Path) > 3 do begin
    if (Path[Length(Path)] = '.') or (Path[Length(Path)] = ' ') then Exit;
    Attr := GetFileAttributes(Path);
    if Attr = -1 then begin
      Err := DLLGetLastError;
      if (Err <> 2) and (Err <> 3) then Exit;
    end else begin
      if (Attr and (FILE_ATTRIBUTE_DIRECTORY or ReparsePoint)) <> FILE_ATTRIBUTE_DIRECTORY then Exit;
      if not FindFirst(Path, Info) then Exit;
      FindClose(Info);
      if not SameText(Info.Name, ExtractFileName(Path)) then Exit;
    end;
    Path := ExtractFileDir(Path);
  end;
  Result := True;
end;

function Overlaps(Dir, Data: String): Boolean;
begin
  Data := VolumePath(ExpandConstant(Data));
  Result := (Data <> '') and (SameText(Copy(Dir, 1, Length(Data)), Data)
    or SameText(Copy(Data, 1, Length(Dir)), Dir));
end;

function InAppUpdate: Boolean;
begin
  Result := ExpandConstant('{param:ISLANDUPDATE|}') <> '';
end;

function RestartAfterUpdate: Boolean;
begin
  { 旧宿主未传参数时仍自动重启；退出时更新只安装，不再拉起应用。 }
  Result := InAppUpdate and (ExpandConstant('{param:ISLANDRESTART|1}') = '1');
end;

function FirstInstall: Boolean;
begin
  { 保留数据重装和 ZIP 迁移沿用本机运行状态；没有插件不等于从未启动。 }
  Result := not InAppUpdate and not RegKeyExists(HKCU, AppKey)
    and not FileExists(ExpandConstant(Roaming + '\config.toml'))
    and not DirExists(ExpandConstant(LocalData + '\state'))
    and not FileExists(ExpandConstant(LocalData + '\packages\index.toml'));
end;

function DefaultAutostart: Boolean;
begin
  { 与宿主开关一致，Run 的 260 个字符包括命令两端的引号。 }
  Result := FirstInstall and (Length(ExpandConstant('"{app}\island.exe"')) <= 260);
end;

function OfferDesktopIcon: Boolean;
begin
  { 旧版没有任务记录，单靠 checkedonce 仍会在静默升级时补建。已有同名快捷方式不接管。 }
  Result := (not WizardSilent or not RegKeyExists(HKCU, AppKey))
    and not FileExists(ExpandConstant('{autodesktop}\{#SetupSetting("AppName")}.lnk'));
end;

function ValidDestination(Dir: String): Boolean;
var
  Path, Previous: String;
begin
  Result := False;
  Path := VolumePath(Dir);
  if not PlainDirectory(Dir + '\plugins') or not PlainDirectory(ExpandConstant(Roaming))
    or not PlainDirectory(ExpandConstant(LocalData + '\shadow'))
    or Overlaps(Path, Roaming) or Overlaps(Path, LocalData) then Exit;
  if InAppUpdate or RegKeyExists(HKCU, AppKey) then begin
    { 上次路径可能已被其他程序复用，不能只凭注册表放行覆盖。 }
    if not RegQueryStringValue(HKCU, AppKey, 'Inno Setup: App Path', Previous)
      or (Previous <> Dir) or not FileExists(Dir + '\island.exe')
      or not FileExists(Dir + '\lua51.dll') or not FileExists(Dir + '\manifest.json') then Exit;
  end else if DirExists(Dir) and (IsEmptyDirectory(Dir) = 0) then Exit;
  Result := True;
end;

function OpenHost(Access: Cardinal; Inherit: Integer; PID: Cardinal): Cardinal;
  external 'OpenProcess@kernel32.dll stdcall setuponly';
function OpenReady(Access: Cardinal; Inherit: Integer; Name: String): Cardinal;
  external 'OpenEventW@kernel32.dll stdcall setuponly';
function SignalReady(Handle: Cardinal): Integer;
  external 'SetEvent@kernel32.dll stdcall setuponly';
function WaitForObject(Handle, Millis: Cardinal): Cardinal;
  external 'WaitForSingleObject@kernel32.dll stdcall setuponly';
function HostExitCode(Handle: Cardinal; var Code: Cardinal): Integer;
  external 'GetExitCodeProcess@kernel32.dll stdcall setuponly';
procedure CloseObject(Handle: Cardinal);
  external 'CloseHandle@kernel32.dll stdcall setuponly';

<event('InitializeSetup')>
function WaitForIsland: Boolean;
var
  Attempt: String;
  Host, Ready, Code: Cardinal;
begin
  Result := not InAppUpdate;
  if Result then Exit;
  Attempt := ExpandConstant('{param:ISLANDUPDATE|}');
  if not WizardSilent or not ValidDestination(ExpandConstant('{param:DIR|}')) then Exit;
  { Inno 在 InitializeSetup 后检查 AppMutex。先持有进程句柄再通知宿主退出，
    最多等 30 秒供插件卸载与配置落盘；失败或超时均不覆盖程序。 }
  Host := OpenHost($101000, 0, StrToIntDef(Copy(Attempt, 1, Pos('.', Attempt) - 1), 0));
  if Host = 0 then Exit;
  Ready := OpenReady($100002, 0, 'Local\Island.Update.' + Attempt);
  if Ready <> 0 then begin
    { 就绪事件由宿主等待后自动复位。宿主已超时、后来又正常退出时，
      迟到的信号仍留在事件中，此次安装必须作废。 }
    Result := (SignalReady(Ready) <> 0) and (WaitForObject(Host, 30000) = 0)
      and (HostExitCode(Host, Code) <> 0) and (Code = 0)
      and (WaitForObject(Ready, 0) = WaitTimeout);
    CloseObject(Ready);
  end;
  CloseObject(Host);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  { 宿主退出后，在写入前统一复核向导和静默 /DIR。 }
  if ValidDestination(WizardDirValue) then Result := ''
  else Result := CustomMessage('BadDir');
end;

{ Windows 任务对话框提供默认未选中的验证框，取消、关闭或创建失败均中止卸载。 }
type
  TTaskDialogConfig = record
    Size, Parent, Instance, Flags, Buttons: Cardinal;
    Title: String;
    Icon: Cardinal;
    Instruction, Content: String;
    Count, Items, DefaultButton, RadioCount, Radios, DefaultRadio: Cardinal;
    Verification: String;
    Expanded, ExpandedText, CollapsedText, FooterIcon, Footer, Callback, CallbackData, Width: Cardinal;
  end;

function TaskDialogIndirect(var Config: TTaskDialogConfig; var Button, Radio, Checked: Integer): Integer;
  external 'TaskDialogIndirect@comctl32.dll stdcall uninstallonly';

function CurrentInstallation: Boolean;
var
  Dir, Command: String;
begin
  Result := RegQueryStringValue(HKCU, AppKey, 'Inno Setup: App Path', Dir)
    and (Dir = ExpandConstant('{app}')) and PlainDirectory(Dir + '\plugins')
    and RegQueryStringValue(HKCU, AppKey, 'UninstallString', Command)
    and (RemoveQuotes(Command) = ExpandConstant('{uninstallexe}'));
end;

function InitializeUninstall: Boolean;
var
  Dialog: TTaskDialogConfig;
  Button, Radio, Checked: Integer;
begin
  Result := CurrentInstallation;
  if not Result then begin
    Warn('NotCurrent', UninstallSilent);
    Exit;
  end;
  if UninstallSilent then Exit;
  Dialog.Size := SizeOf(Dialog);
  Dialog.Buttons := 1 or 8; { TDCBF_OK_BUTTON | TDCBF_CANCEL_BUTTON }
  Dialog.Title := CustomMessage('DataTitle');
  Dialog.Instruction := CustomMessage('DataPrompt');
  Dialog.Content := CustomMessage('DataDetail');
  Dialog.Verification := CustomMessage('ClearData');
  Result := (TaskDialogIndirect(Dialog, Button, Radio, Checked) = 0) and (Button = IDOK);
  ClearData := Result and (Checked <> 0);
end;

function ContainsOnly(Text, Chars: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to Length(Text) do
    if Pos(Text[I], Chars) = 0 then Exit;
  Result := Text <> '';
end;

function IsConfig(Name: String): Boolean;
var
  Parts: TArrayOfString;
begin
  { 配置原子替换可能留下 .island-write-<pid>-<序号>.tmp；旧 plugins 源码不归宿主管理。 }
  Parts := StringSplit(Name, ['-'], stAll);
  Result := (Name = 'config.toml') or ((GetArrayLength(Parts) = 4) and
    (Parts[0] = '.island') and (Parts[1] = 'write') and ContainsOnly(Parts[2], '0123456789')
    and (ExtractFileExt(Parts[3]) = '.tmp') and ContainsOnly(ChangeFileExt(Parts[3], ''), '0123456789'));
end;

function ClearFolder(Root: String; Local: Boolean): Boolean;
var
  Info: TFindRec;
  Name: String;
begin
  Root := ExpandConstant(Root);
  Result := PlainDirectory(Root);
  if not Result or not DirExists(Root) then Exit;
  Result := FindFirst(Root + '\*', Info);
  if not Result then Exit;
  try
    repeat
      Name := Lowercase(Info.Name);
      if (Local and ((Name = 'packages') or (Name = 'storage') or (Name = 'logs') or (Name = 'store-cache')
        or (Name = 'shadow') or (Name = 'state') or (Name = 'updates')))
        or (not Local and IsConfig(Name)) then begin
        { 大小写敏感卷上 LOGS 可能是另一个目录，歧义项只提示，不递归。 }
        if (Name <> Info.Name) or ((Info.Attributes and ReparsePoint) <> 0)
          or (((Info.Attributes and FILE_ATTRIBUTE_DIRECTORY) <> 0) <> Local)
          or not DelTree(Root + '\' + Info.Name, Local, True, Local) then Result := False;
      end;
    until not FindNext(Info);
  finally
    FindClose(Info);
  end;
  RemoveDir(Root); { 只移除空目录，保留未识别的文件。 }
end;

function CredEnumerate(Filter: String; Flags: Cardinal; var Count, Entries: Cardinal): Integer;
  external 'CredEnumerateW@advapi32.dll stdcall uninstallonly';
function CredDelete(Target: String; Kind, Flags: Cardinal): Integer;
  external 'CredDeleteW@advapi32.dll stdcall uninstallonly';
procedure CredFree(Entries: Cardinal);
  external 'CredFree@advapi32.dll stdcall uninstallonly';
procedure ReadDWord(var Value: Cardinal; Address, Bytes: Cardinal);
  external 'RtlMoveMemory@kernel32.dll stdcall uninstallonly';

function PluginTarget(Name, Prefix: String): Boolean;
var
  Separator: Integer;
begin
  { 与 island-script 的来源摘要、插件 ID 和非空槽名对齐。槽名本身可以含冒号。 }
  Result := False;
  if Copy(Name, 1, Length(Prefix)) <> Prefix then Exit;
  Delete(Name, 1, Length(Prefix));
  if (Copy(Name, 65, 1) <> ':') or not ContainsOnly(Copy(Name, 1, 64), '0123456789abcdef') then Exit;
  Delete(Name, 1, 65);
  Separator := Pos(':', Name);
  Result := (Separator > 1) and (Separator < Length(Name)) and (Copy(Name, 1, Separator - 1) <> 'host')
    and ContainsOnly(Copy(Name, 1, Separator - 1), 'abcdefghijklmnopqrstuvwxyz0123456789-');
end;

function ClearCredentials(Prefix: String): Boolean;
var
  Count, Entries, Entry, Kind, Target, I: Cardinal;
  Name: String;
begin
  if CredEnumerate(Prefix + '*', 0, Count, Entries) = 0 then begin
    Result := DLLGetLastError = NotFound;
    Exit;
  end;
  Result := True;
  try
    { Inno 6 的卸载进程为 32 位。只读指针数组中 CREDENTIALW 的 Type 和 TargetName，
      不访问凭据正文，不记录目标名；所有指针在 CredFree 前有效。 }
    for I := 1 to Count do begin
      ReadDWord(Entry, Entries + (I - 1) * 4, 4);
      ReadDWord(Kind, Entry + 4, 4);
      if Kind = GenericCredential then begin
        ReadDWord(Target, Entry + 8, 4);
        Name := CastIntegerToString(Target);
        if PluginTarget(Name, Prefix) and (CredDelete(Name, Kind, 0) = 0)
          and (DLLGetLastError <> NotFound) then Result := False;
      end;
    end;
  finally
    CredFree(Entries);
  end;
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Ok: Boolean;
  Command: String;
begin
  if Step = usUninstall then begin
    if not CurrentInstallation then begin
      Warn('NotCurrent', UninstallSilent);
      Abort;
    end;
    { 不删除安装后用户改选的其他打开方式。 }
    if RegQueryStringValue(HKCU, 'Software\Classes\.island', '', Command)
      and (Command = 'NodeLane.Island.Plugin') then
      RegDeleteValue(HKCU, 'Software\Classes\.island', '');
  end;
  if Step <> usPostUninstall then Exit;
  if RegQueryStringValue(HKCU, RunKey, RunValue, Command)
    and SameText(Command, ExpandConstant('"{app}\island.exe"')) and not RegDeleteValue(HKCU, RunKey, RunValue) then
    Warn('RunFailed', UninstallSilent);
  if not ClearData then Exit;
  if FileExists(ExpandConstant('{app}\island.exe')) or CheckForMutexes('{#SetupSetting("AppMutex")}') then begin
    Warn('DataFailed', False);
    Exit;
  end;
  { 确认和运行检查均可取消。卸载结束后才清理，一项失败不跳过其余项。 }
  Ok := ClearFolder(Roaming, False);
  if not ClearFolder(LocalData, True) then Ok := False;
  if not ClearCredentials('Island-key-') then Ok := False;
  if not ClearCredentials('Island-file-') then Ok := False;
  if not Ok then Warn('DataFailed', False);
end;
