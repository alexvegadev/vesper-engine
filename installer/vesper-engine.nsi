; Vesper Engine — NSIS Modern UI 2 Windows Installer
; Build with: makensis /DVERSION=0.1.0 installer\vesper-engine.nsi

!include "MUI2.nsh"

!ifndef VERSION
  !define VERSION "0.1.0"
!endif

!define APP_NAME "Vesper Engine"
!define APP_PUBLISHER "Vesper Engine Contributors"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\VesperEngine"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define STARTUP_APPROVED_KEY "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"

Name "${APP_NAME} ${VERSION}"
OutFile "..\dist\vesper-engine-${VERSION}-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\VesperEngine"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
Unicode true

!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\vesper-ui.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Launch Vesper Engine"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Section "Vesper Engine (Core Daemon, CLI & UI)" SecCore
  SectionIn RO
  SetOutPath "$INSTDIR"

  ; Gracefully stop any running vesper-daemon before replacing binaries
  IfFileExists "$INSTDIR\vesper-cli.exe" 0 +2
    nsExec::ExecToLog '"$INSTDIR\vesper-cli.exe" shutdown'

  File "..\target\release\vesper-daemon.exe"
  File "..\target\release\vesper-cli.exe"
  File "..\target\release\vesper-ui.exe"

  ; Start Menu shortcuts
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\vesper-ui.exe"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Quick Switcher HUD.lnk" "$INSTDIR\vesper-ui.exe" "--hud"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\uninstall.exe"

  ; Uninstaller & Add/Remove Programs registration
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section "Start Vesper Engine with Windows (Background Daemon & Tray)" SecAutostart
  WriteRegStr HKCU "${RUN_KEY}" "VesperEngineDaemon" '"$INSTDIR\vesper-daemon.exe"'
  ; Clean up legacy v0.1.2 UI autostart entry (system tray now lives in vesper-daemon)
  DeleteRegValue HKCU "${RUN_KEY}" "VesperEngineUI"
  DeleteRegValue HKCU "${STARTUP_APPROVED_KEY}" "VesperEngineUI"
SectionEnd

Section "Uninstall"
  IfFileExists "$INSTDIR\vesper-cli.exe" 0 +2
    nsExec::ExecToLog '"$INSTDIR\vesper-cli.exe" shutdown'

  Delete "$INSTDIR\vesper-daemon.exe"
  Delete "$INSTDIR\vesper-cli.exe"
  Delete "$INSTDIR\vesper-ui.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Quick Switcher HUD.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  DeleteRegValue HKCU "${RUN_KEY}" "VesperEngineDaemon"
  DeleteRegValue HKCU "${RUN_KEY}" "VesperEngineUI"
  DeleteRegValue HKCU "${STARTUP_APPROVED_KEY}" "VesperEngineDaemon"
  DeleteRegValue HKCU "${STARTUP_APPROVED_KEY}" "VesperEngineUI"
  DeleteRegKey HKCU "${UNINST_KEY}"
SectionEnd
