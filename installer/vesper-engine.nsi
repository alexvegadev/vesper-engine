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

Name "${APP_NAME}"
Caption "${APP_NAME} Setup"
UninstallCaption "Uninstall ${APP_NAME}"
BrandingText "${APP_NAME}  ${VERSION}"
SetFont "Segoe UI" 9
ManifestDPIAware true
OutFile "..\dist\vesper-engine-${VERSION}-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\VesperEngine"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
Unicode true

!define MUI_ICON "assets\vesper.ico"
!define MUI_UNICON "assets\vesper.ico"
; Native bitmap control sizes for Segoe UI 9 at 96 DPI. MUI scales them at higher DPI.
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_RIGHT
!define MUI_HEADERIMAGE_BITMAP "assets\header.bmp"
!define MUI_WELCOMEFINISHPAGE_BITMAP "assets\sidebar.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "assets\sidebar.bmp"
!define MUI_TEXTCOLOR "182343"
!define MUI_ABORTWARNING
!define MUI_COMPONENTSPAGE_SMALLDESC

!define MUI_PAGE_CUSTOMFUNCTION_SHOW StyleWelcome
!define MUI_WELCOMEPAGE_TITLE "Set up ${APP_NAME}"
!define MUI_WELCOMEPAGE_TEXT "Turn videos, web pages, and shaders into live wallpapers for each display.$\r$\n$\r$\nSetup will install version ${VERSION} for this account.$\r$\n$\r$\nSelect Next to choose where to install ${APP_NAME} and how it starts."
!insertmacro MUI_PAGE_WELCOME

!define MUI_PAGE_HEADER_TEXT "Installation folder"
!define MUI_PAGE_HEADER_SUBTEXT "Choose where to install ${APP_NAME}."
!define MUI_DIRECTORYPAGE_TEXT_TOP "Use the suggested folder or select Browse to choose another location."
!define MUI_DIRECTORYPAGE_TEXT_DESTINATION "Install to"
!insertmacro MUI_PAGE_DIRECTORY

!define MUI_PAGE_HEADER_TEXT "Startup options"
!define MUI_PAGE_HEADER_SUBTEXT "Choose how ${APP_NAME} starts."
!define MUI_COMPONENTSPAGE_TEXT_TOP "Start ${APP_NAME} at sign-in to keep your live wallpaper active. You can change this preference later in Settings."
!define MUI_COMPONENTSPAGE_TEXT_COMPLIST "Components"
!define MUI_COMPONENTSPAGE_TEXT_DESCRIPTION_INFO "Select a component to learn more."
!insertmacro MUI_PAGE_COMPONENTS

!insertmacro MUI_PAGE_INSTFILES

!define MUI_PAGE_CUSTOMFUNCTION_SHOW StyleFinish
!define MUI_FINISHPAGE_TITLE "${APP_NAME} is ready"
!define MUI_FINISHPAGE_TEXT "Open the Control Center to choose your first live wallpaper. You can also find ${APP_NAME} in the Start menu."
!define MUI_FINISHPAGE_RUN "$INSTDIR\vesper-ui.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Open ${APP_NAME}"
!insertmacro MUI_PAGE_FINISH

!define MUI_PAGE_HEADER_TEXT "Uninstall ${APP_NAME}"
!define MUI_PAGE_HEADER_SUBTEXT "Remove the app from your Windows account."
!define MUI_UNCONFIRMPAGE_TEXT_TOP "This removes ${APP_NAME}, its shortcuts, and its startup entry. Your wallpaper library and settings will be kept."
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!define MUI_PAGE_CUSTOMFUNCTION_SHOW un.StyleFinish
!define MUI_FINISHPAGE_TITLE "${APP_NAME} removed"
!define MUI_FINISHPAGE_TEXT "Your wallpaper library and settings are still available if you install ${APP_NAME} again."
!insertmacro MUI_UNPAGE_FINISH

!insertmacro MUI_LANGUAGE "English"

; Use the same heading size as the MSI on the full-height artwork pages.
Var HeadingFont
Var BodyFont
!macro StyleWizardPage FUNCTION PAGE
  Function ${FUNCTION}
    ${If} $HeadingFont == ""
      CreateFont $HeadingFont "Segoe UI" 14 700
      CreateFont $BodyFont "Segoe UI" 10 400
    ${EndIf}
    SendMessage $mui.${PAGE}.Title ${WM_SETFONT} $HeadingFont 1
    SendMessage $mui.${PAGE}.Text ${WM_SETFONT} $BodyFont 1
  FunctionEnd
!macroend
!insertmacro StyleWizardPage StyleWelcome WelcomePage
!insertmacro StyleWizardPage StyleFinish FinishPage
!insertmacro StyleWizardPage un.StyleFinish FinishPage

Section "${APP_NAME} (required)" SecCore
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
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" '"$INSTDIR\vesper-ui.exe",0'
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section "Start with Windows" SecAutostart
  WriteRegStr HKCU "${RUN_KEY}" "VesperEngineDaemon" '"$INSTDIR\vesper-daemon.exe"'
  ; Clean up legacy v0.1.2 UI autostart entry (system tray now lives in vesper-daemon)
  DeleteRegValue HKCU "${RUN_KEY}" "VesperEngineUI"
  DeleteRegValue HKCU "${STARTUP_APPROVED_KEY}" "VesperEngineUI"
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} "Installs the Control Center, wallpaper engine, and command-line tools."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecAutostart} "Starts the wallpaper engine and system tray icon at sign-in without opening the Control Center."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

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
