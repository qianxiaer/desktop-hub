; DesktopHub NSIS 安装包脚本
; 由 CI 用 makensis 编译，必填定义：
;   /DVERSION=0.2.1            版本号（X.Y.Z）
;   /DEXE_PATH=<path>          待打包的 desktop-hub.exe 路径
;   /DOUTFILE=<path>           安装包输出路径（DesktopHub_<版本>_x64-setup.exe）
; 可选：
;   /DWITH_ICON /DICON_PATH=<path>   app_icon.ico 存在时传入
;
; 静默安装：DesktopHub_<版本>_x64-setup.exe /S
; 更新器静默安装并在成功后拉起新版：... /S /RELAUNCH=1

Unicode True
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "WinMessages.nsh"

!insertmacro GetParameters
!insertmacro GetOptions

!ifndef VERSION
  !error "必须用 /DVERSION=X.Y.Z 传入版本号"
!endif
!ifndef EXE_PATH
  !error "必须用 /DEXE_PATH=<path> 传入 desktop-hub.exe 路径"
!endif
!ifndef OUTFILE
  !error "必须用 /DOUTFILE=<path> 传入安装包输出路径"
!endif

Name "DesktopHub"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\DesktopHub"
InstallDirRegKey HKLM "Software\DesktopHub" "InstallDir"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
BrandingText "DesktopHub ${VERSION}"

; PE 版本信息：FileVersion 必须是 ${VERSION}.0，客户端与发版 workflow 强校验
VIProductVersion "${VERSION}.0"
VIFileVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "DesktopHub"
VIAddVersionKey "FileDescription" "DesktopHub 安装包 - 桌面极简收纳盒"
VIAddVersionKey "FileVersion" "${VERSION}.0"
VIAddVersionKey "ProductVersion" "${VERSION}.0"
VIAddVersionKey "CompanyName" "DesktopHub"
VIAddVersionKey "LegalCopyright" "DesktopHub"

!ifdef WITH_ICON
  !define MUI_ICON "${ICON_PATH}"
  !define MUI_UNICON "${ICON_PATH}"
!endif
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\desktop-hub.exe"
!define MUI_FINISHPAGE_RUN_TEXT "立即运行 DesktopHub"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

Var PrevInstallDir
Var PrevVersion
Var HasPrevInstall

!macro STOP_DESKTOP_HUB
  DetailPrint "正在关闭运行中的 DesktopHub..."
  FindWindow $0 "DesktopHubTrayClass"
  ${If} $0 != 0
    SendMessage $0 ${WM_CLOSE} 0 0
    Sleep 200
  ${EndIf}
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /T /IM desktop-hub.exe'
  Pop $0
  Sleep 400
!macroend

!macro WAIT_DELETE_EXE EXE_FILE
  StrCpy $R8 0
  ${DoWhile} ${FileExists} "${EXE_FILE}"
    ClearErrors
    Delete "${EXE_FILE}"
    ${IfNot} ${Errors}
      ${ExitDo}
    ${EndIf}
    IntOp $R8 $R8 + 1
    ${If} $R8 >= 10
      ${ExitDo}
    ${EndIf}
    Sleep 300
  ${Loop}
!macroend

Function .onInit
  StrCpy $PrevInstallDir ""
  StrCpy $PrevVersion ""
  StrCpy $HasPrevInstall "0"

  ReadRegStr $PrevInstallDir HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\DesktopHub" "InstallLocation"
  ${If} $PrevInstallDir == ""
    ReadRegStr $PrevInstallDir HKLM "Software\DesktopHub" "InstallDir"
  ${EndIf}
  ReadRegStr $PrevVersion HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\DesktopHub" "DisplayVersion"

  ${If} $PrevInstallDir != ""
    ${If} ${FileExists} "$PrevInstallDir\uninstall.exe"
    ${OrIf} ${FileExists} "$PrevInstallDir\desktop-hub.exe"
      StrCpy $HasPrevInstall "1"
    ${EndIf}
  ${EndIf}

  ${If} $HasPrevInstall == "1"
    ${Unless} ${Silent}
      ${If} $PrevVersion != ""
        StrCpy $R0 "检测到本机已安装 DesktopHub $PrevVersion（$PrevInstallDir）。$\r$\n$\r$\n点击「确定」将在安装新版本前自动关闭运行中的程序并先卸载旧版本（您的桌面收纳数据保留在「文档\DesktopHub」，不会删除）。$\r$\n点击「取消」退出安装。"
      ${Else}
        StrCpy $R0 "检测到本机已安装旧版 DesktopHub（$PrevInstallDir）。$\r$\n$\r$\n点击「确定」将在安装新版本前自动关闭运行中的程序并先卸载旧版本（您的桌面收纳数据保留在「文档\DesktopHub」，不会删除）。$\r$\n点击「取消」退出安装。"
      ${EndIf}
      MessageBox MB_OKCANCEL|MB_ICONINFORMATION "$R0" /SD IDOK IDOK +2
      Abort
    ${EndUnless}
  ${EndIf}
FunctionEnd

Function StopRunningDesktopHub
  !insertmacro STOP_DESKTOP_HUB
FunctionEnd

Function un.StopRunningDesktopHub
  !insertmacro STOP_DESKTOP_HUB
FunctionEnd

Section "DesktopHub" SecMain
  Call StopRunningDesktopHub

  ${If} $HasPrevInstall == "1"
    DetailPrint "正在卸载旧版本 DesktopHub..."
    ${If} ${FileExists} "$PrevInstallDir\uninstall.exe"
      ExecWait '"$PrevInstallDir\uninstall.exe" /S _?=$PrevInstallDir' $0
      Delete "$PrevInstallDir\uninstall.exe"
    ${EndIf}
    !insertmacro WAIT_DELETE_EXE "$PrevInstallDir\desktop-hub.exe"
    Delete "$PrevInstallDir\desktop-hub.exe.old"
    ${If} $PrevInstallDir != $INSTDIR
      RMDir "$PrevInstallDir"
    ${EndIf}
  ${EndIf}

  !insertmacro WAIT_DELETE_EXE "$INSTDIR\desktop-hub.exe"

  SetOutPath "$INSTDIR"
  File "/oname=desktop-hub.exe" "${EXE_PATH}"

  CreateDirectory "$SMPROGRAMS\DesktopHub"
  Delete "$SMPROGRAMS\DesktopHub\*.lnk"
  CreateShortcut "$SMPROGRAMS\DesktopHub\DesktopHub.lnk" "$INSTDIR\desktop-hub.exe" "" "$INSTDIR\desktop-hub.exe" 0
  CreateShortcut "$SMPROGRAMS\DesktopHub\卸载 DesktopHub.lnk" "$INSTDIR\uninstall.exe"
  CreateShortcut "$DESKTOP\DesktopHub.lnk" "$INSTDIR\desktop-hub.exe" "" "$INSTDIR\desktop-hub.exe" 0

  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKLM "Software\DesktopHub" "InstallDir" "$INSTDIR"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\DesktopHub" "DisplayName" "DesktopHub"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\DesktopHub" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\DesktopHub" "Publisher" "DesktopHub"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\DesktopHub" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\DesktopHub" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\DesktopHub" "DisplayIcon" "$INSTDIR\desktop-hub.exe"
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\DesktopHub" "NoModify" 1
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\DesktopHub" "NoRepair" 1

  ; 强制刷新 Windows Explorer 图标缓存，避免旧版空白快捷方式残留
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, i 0, i 0)'
SectionEnd

Section "Uninstall"
  Call un.StopRunningDesktopHub
  !insertmacro WAIT_DELETE_EXE "$INSTDIR\desktop-hub.exe"
  Delete "$INSTDIR\desktop-hub.exe.old"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$DESKTOP\DesktopHub.lnk"
  Delete "$SMPROGRAMS\DesktopHub\DesktopHub.lnk"
  Delete "$SMPROGRAMS\DesktopHub\卸载 DesktopHub.lnk"
  Delete "$SMPROGRAMS\DesktopHub\*.lnk"
  RMDir "$SMPROGRAMS\DesktopHub"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\DesktopHub"
  DeleteRegKey HKLM "Software\DesktopHub"
  ; 用户数据在「文档\DesktopHub」下，卸载不删除
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, i 0, i 0)'
SectionEnd

Function .onInstSuccess
  ; 更新器以 /S /RELAUNCH=1 静默安装时，成功后拉起新版；
  ; 手工静默安装不带该参数，不自动启动。
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/RELAUNCH=" $R1
  ${IfNot} ${Errors}
    ${If} $R1 == "1"
      Exec '"$INSTDIR\desktop-hub.exe"'
    ${EndIf}
  ${EndIf}
FunctionEnd
