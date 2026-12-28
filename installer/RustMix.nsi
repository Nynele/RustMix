; RustMix NSIS Installer Script (Unicode, DPI-aware, MUI2)
; License: GNU General Public License v3.0 only (GPL-3.0-only)
; Bundles:
;   - rustmix-winui.exe + self-contained Windows App SDK runtime
;   - Unmodified, Authenticode-signed usbip-win2 (v.0.9.8.1) with BSD 2-Clause notice
;
; Build via: installer\build-installer.ps1
; Or directly: makensis /DAPP_VERSION=0.1.0 /DSTAGE_DIR=...\installer\stage installer\RustMix.nsi

Unicode true

!ifndef APP_VERSION
  !define APP_VERSION "0.2.0"
!endif
!ifndef APP_VI_VERSION
  !define APP_VI_VERSION "0.2.0.0"
!endif
!ifndef ROOT_DIR
  !define ROOT_DIR ".."
!endif
!ifndef STAGE_DIR
  !define STAGE_DIR "stage"
!endif
!ifndef VENDOR_DIR
  !define VENDOR_DIR "vendor"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "out\RustMix-Setup.exe"
!endif

!define APP_NAME "RustMix"
!define APP_PUBLISHER "Nynele"
!define APP_URL "https://github.com/Nynele/RustMix"
!define APP_EXE "rustmix-winui.exe"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\RustMix"
!define APP_REG_KEY "Software\RustMix"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define USBIP_INSTALLER "USBip-0.9.8.1-x64.exe"
!define USBIP_VERSION "0.9.8.1"

Name "${APP_NAME} ${APP_VERSION}"
OutFile "${OUT_FILE}"
InstallDir "$PROGRAMFILES64\${APP_NAME}"
InstallDirRegKey HKLM "${APP_REG_KEY}" "InstallDir"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
ManifestDPIAware true
ShowInstDetails show
ShowUninstDetails show
BrandingText "${APP_NAME} ${APP_VERSION} - GPL-3.0-only"

; Windows PE Version Information
VIProductVersion "${APP_VI_VERSION}"
VIAddVersionKey /LANG=1033 "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=1033 "CompanyName" "${APP_PUBLISHER}"
VIAddVersionKey /LANG=1033 "FileDescription" "${APP_NAME} Windows Audio Mixer Setup"
VIAddVersionKey /LANG=1033 "FileVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=1033 "ProductVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=1033 "LegalCopyright" "Copyright (c) 2026 ${APP_PUBLISHER}"
VIAddVersionKey /LANG=1033 "OriginalFilename" "RustMix-Setup.exe"

!include "MUI2.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"

; MUI2 Branding & Icons
!define MUI_ICON "${ROOT_DIR}\assets\icon.ico"
!define MUI_UNICON "${ROOT_DIR}\assets\icon.ico"
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_RIGHT
!define MUI_HEADERIMAGE_BITMAP "${ROOT_DIR}\installer\assets\header.bmp"
!define MUI_WELCOMEFINISHPAGE_BITMAP "${ROOT_DIR}\installer\assets\welcome.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "${ROOT_DIR}\installer\assets\welcome.bmp"
!define MUI_ABORTWARNING

; Welcome Page Copy
!define MUI_WELCOMEPAGE_TITLE "Welcome to ${APP_NAME} Setup"
!define MUI_WELCOMEPAGE_TEXT "This wizard will install ${APP_NAME} ${APP_VERSION}, a native Windows audio mixer with per-channel routing, DSP, EQ, and virtual audio devices.$\r$\n$\r$\nIncluded in this installer:$\r$\n  - ${APP_NAME} (self-contained Windows App SDK runtime)$\r$\n  - Unmodified, signed usbip-win2 ${USBIP_VERSION} (BSD 2-Clause)$\r$\n$\r$\nClick Next to continue."

; License Page Copy
!define MUI_LICENSEPAGE_TEXT_TOP "Please review the GNU General Public License v3.0 (GPL-3.0-only) before installing ${APP_NAME}."
!define MUI_LICENSEPAGE_CHECKBOX

; Finish Page Options
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Launch ${APP_NAME}"
!define MUI_FINISHPAGE_SHOWREADME "$INSTDIR\THIRD_PARTY_NOTICES.md"
!define MUI_FINISHPAGE_SHOWREADME_TEXT "View Third-Party Notices (usbip-win2 BSD 2-Clause)"
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED

; Installer Pages
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipPageOnUpdate
!insertmacro MUI_PAGE_WELCOME
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipPageOnUpdate
!insertmacro MUI_PAGE_LICENSE "${ROOT_DIR}\LICENSE"
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipPageOnUpdate
!insertmacro MUI_PAGE_COMPONENTS
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipPageOnUpdate
!insertmacro MUI_PAGE_DIRECTORY
!define MUI_PAGE_CUSTOMFUNCTION_PRE UpdateInstFilesPre
!insertmacro MUI_PAGE_INSTFILES
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipPageOnUpdate
!insertmacro MUI_PAGE_FINISH

; Uninstaller Pages
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_UNPAGE_FINISH

!insertmacro MUI_LANGUAGE "English"

; Optional CLI switches for silent/update installs
Var /GLOBAL FlagNoDesktop
Var /GLOBAL FlagNoStartMenu
Var /GLOBAL FlagAutoStart
Var /GLOBAL FlagSkipUsbip
Var /GLOBAL FlagUpdate

Function SkipPageOnUpdate
  ${If} $FlagUpdate == "1"
    Abort
  ${EndIf}
FunctionEnd

Function UpdateInstFilesPre
  ${If} $FlagUpdate == "1"
    SetAutoClose true
  ${EndIf}
FunctionEnd

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP|MB_OK "${APP_NAME} requires 64-bit Windows."
    Abort
  ${EndIf}

  StrCpy $FlagNoDesktop "0"
  StrCpy $FlagNoStartMenu "0"
  StrCpy $FlagAutoStart "0"
  StrCpy $FlagSkipUsbip "0"
  StrCpy $FlagUpdate "0"

  ${GetParameters} $R0
  ${GetOptions} $R0 "/UPDATE" $R1
  ${IfNot} ${Errors}
    StrCpy $FlagUpdate "1"
    SetAutoClose true
  ${EndIf}
  ${GetOptions} $R0 "/NODESKTOP" $R1
  ${IfNot} ${Errors}
    StrCpy $FlagNoDesktop "1"
  ${EndIf}
  ${GetOptions} $R0 "/NOSTARTMENU" $R1
  ${IfNot} ${Errors}
    StrCpy $FlagNoStartMenu "1"
  ${EndIf}
  ${GetOptions} $R0 "/AUTOSTART" $R1
  ${IfNot} ${Errors}
    StrCpy $FlagAutoStart "1"
  ${EndIf}
  ${GetOptions} $R0 "/SKIPUSBIP" $R1
  ${IfNot} ${Errors}
    StrCpy $FlagSkipUsbip "1"
  ${EndIf}
FunctionEnd

Section "${APP_NAME} (required)" SecCore
  SectionIn RO

  DetailPrint "[10%] Stopping any running ${APP_NAME} instance..."
  nsExec::ExecToLog 'taskkill /F /IM "${APP_EXE}"'
  nsExec::ExecToLog 'taskkill /F /IM "rustmix.exe"'

  SetOutPath "$INSTDIR"
  DetailPrint "[30%] Installing ${APP_NAME} and self-contained Windows App SDK runtime..."
  File /r "${STAGE_DIR}\*.*"

  DetailPrint "[70%] Installing license and third-party notices..."
  File "${ROOT_DIR}\LICENSE"
  File "${ROOT_DIR}\THIRD_PARTY_NOTICES.md"
  File "/oname=icon.ico" "${ROOT_DIR}\assets\icon.ico"
  File "${ROOT_DIR}\installer\detach-rustmix-devices.ps1"

  WriteUninstaller "$INSTDIR\Uninstall.exe"

  DetailPrint "[85%] Updating registry and uninstall metadata..."

  ; Registry: Install location & Add/Remove Programs
  WriteRegStr HKLM "${APP_REG_KEY}" "InstallDir" "$INSTDIR"
  WriteRegStr HKLM "${APP_REG_KEY}" "Version" "${APP_VERSION}"

  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "URLInfoAbout" "${APP_URL}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\icon.ico"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKLM "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "usbip-win2 Driver (${USBIP_VERSION}, signed)" SecUsbip
  ${If} $FlagSkipUsbip == "1"
    DetailPrint "[92%] Skipping usbip-win2 driver installation (/SKIPUSBIP)."
    Return
  ${EndIf}

  IfFileExists "$PROGRAMFILES64\USBip\usbip.exe" usbip_already_installed usbip_install

usbip_already_installed:
  DetailPrint "[92%] usbip-win2 is already installed at $PROGRAMFILES64\USBip\usbip.exe."
  Goto usbip_done

usbip_install:
  DetailPrint "Extracting unmodified signed ${USBIP_INSTALLER} (BSD 2-Clause)..."
  SetOutPath "$PLUGINSDIR"
  File "${VENDOR_DIR}\${USBIP_INSTALLER}"

  DetailPrint "Installing usbip-win2 ${USBIP_VERSION} silently..."
  ExecWait '"$PLUGINSDIR\${USBIP_INSTALLER}" /VERYSILENT /NORESTART /SUPPRESSMSGBOXES' $0
  DetailPrint "usbip-win2 installer exited with code $0."
  ${If} $0 != 0
    DetailPrint "Warning: usbip-win2 returned exit code $0. Virtual devices may require reboot or manual setup."
  ${EndIf}

usbip_done:
  SetOutPath "$INSTDIR"
SectionEnd

Section "Start Menu Shortcut" SecStartMenu
  ${If} $FlagNoStartMenu == "1"
    DetailPrint "Skipping Start Menu shortcut (/NOSTARTMENU)."
    Return
  ${EndIf}
  DetailPrint "Creating Start Menu shortcuts..."
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\icon.ico" 0
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\icon.ico" 0
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Third-Party Notices.lnk" "$INSTDIR\THIRD_PARTY_NOTICES.md"
SectionEnd

Section "Desktop Shortcut" SecDesktop
  ${If} $FlagNoDesktop == "1"
    DetailPrint "Skipping Desktop shortcut (/NODESKTOP)."
    Return
  ${EndIf}
  DetailPrint "Creating Desktop shortcut..."
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\icon.ico" 0
SectionEnd

Section /o "Start ${APP_NAME} with Windows" SecAutostart
  StrCpy $FlagAutoStart "1"
  DetailPrint "Enabling Start with Windows (HKCU Run)..."
  WriteRegStr HKCU "${RUN_KEY}" "${APP_NAME}" '"$INSTDIR\${APP_EXE}"'
  DetailPrint "[100%] ${APP_NAME} installation complete."
SectionEnd

; Hidden section so /AUTOSTART works in silent installs even when /o is unchecked
Section "-SilentAutostart"
  ${If} $FlagAutoStart == "1"
    DetailPrint "Applying autostart entry (/AUTOSTART)..."
    WriteRegStr HKCU "${RUN_KEY}" "${APP_NAME}" '"$INSTDIR\${APP_EXE}"'
  ${EndIf}
SectionEnd

; Component descriptions shown on mouse hover
!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} "Core ${APP_NAME} application and self-contained Windows App SDK runtime."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecUsbip} "Unmodified, Authenticode-signed usbip-win2 ${USBIP_VERSION} virtual USB/IP client driver (BSD 2-Clause). Skipped if already installed."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecStartMenu} "Creates shortcuts in the Start Menu."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "Creates a shortcut on the Desktop."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecAutostart} "Automatically launches ${APP_NAME} when you sign in to Windows."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; Uninstaller
Section "Uninstall"
  DetailPrint "Stopping running ${APP_NAME} processes..."
  nsExec::ExecToLog 'taskkill /F /IM "${APP_EXE}"'
  nsExec::ExecToLog 'taskkill /F /IM "rustmix.exe"'

  ; Detach ONLY RustMix virtual USB/IP devices (VID 1209, PID 524x). Never run usbip detach --all.
  IfFileExists "$PROGRAMFILES64\USBip\usbip.exe" detach_devices skip_detach

detach_devices:
  DetailPrint "Detaching ${APP_NAME} virtual USB/IP devices (1209:524*)..."
  nsExec::ExecToLog 'powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$INSTDIR\detach-rustmix-devices.ps1"'
  Goto after_detach

skip_detach:
  DetailPrint "usbip-win2 not found; no virtual devices to detach."

after_detach:
  DetailPrint "Removing autostart registry entry..."
  DeleteRegValue HKCU "${RUN_KEY}" "${APP_NAME}"

  DetailPrint "Removing shortcuts..."
  Delete "$DESKTOP\${APP_NAME}.lnk"
  RMDir /r "$SMPROGRAMS\${APP_NAME}"

  DetailPrint "Removing ${APP_NAME} files..."
  RMDir /r "$INSTDIR"

  DetailPrint "Removing registry keys..."
  DeleteRegKey HKLM "${UNINSTALL_KEY}"
  DeleteRegKey HKLM "${APP_REG_KEY}"

  DetailPrint "${APP_NAME} has been uninstalled."
SectionEnd
