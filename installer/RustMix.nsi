; RustMix NSIS Installer Script (MUI2)
; Builds RustMix-Setup.exe bundling:
;   - rustmix-winui.exe + self-contained Windows App SDK runtime
;   - Unmodified WHLK-signed usbip-win2 installer (optional, default on)
;   - PolyForm Noncommercial 1.0.0 LICENSE + BSD 2-Clause notice for usbip-win2
;
; Compile with:
;   makensis /DAPP_VERSION=0.1.0 /DSTAGE_DIR=path\to\stage /DOUT_FILE=path\to\RustMix-Setup.exe installer\RustMix.nsi

Unicode True
SetCompressor /SOLID lzma

!ifndef APP_VERSION
  !define APP_VERSION "0.1.0"
!endif

!ifndef APP_NAME
  !define APP_NAME "RustMix"
!endif

!ifndef APP_PUBLISHER
  !define APP_PUBLISHER "Nynele"
!endif

!ifndef APP_URL
  !define APP_URL "https://github.com/Nynele/RustMix"
!endif

!ifndef APP_EXE
  !define APP_EXE "rustmix-winui.exe"
!endif

!ifndef STAGE_DIR
  !define STAGE_DIR "stage"
!endif

!ifndef OUT_FILE
  !define OUT_FILE "RustMix-Setup.exe"
!endif

!define USBIP_INSTALLER "USBip-0.9.8.1-x64.exe"
!define UNINSTALL_REG_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"
!define AUTOSTART_REG_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

; ---------------------------------------------------------------------------
; General Attributes
; ---------------------------------------------------------------------------
Name "${APP_NAME} ${APP_VERSION}"
OutFile "${OUT_FILE}"
InstallDir "$PROGRAMFILES64\${APP_NAME}"
InstallDirRegKey HKLM "${UNINSTALL_REG_KEY}" "InstallLocation"
RequestExecutionLevel admin
BrandingText "${APP_NAME} Setup — Every app. Its own channel."
ShowInstDetails show
ShowUninstDetails show
ManifestDPIAware true

; File version metadata
VIProductVersion "${APP_VERSION}.0"
VIAddVersionKey /LANG=1033 "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=1033 "CompanyName" "${APP_PUBLISHER}"
VIAddVersionKey /LANG=1033 "FileDescription" "${APP_NAME} Setup"
VIAddVersionKey /LANG=1033 "FileVersion" "${APP_VERSION}.0"
VIAddVersionKey /LANG=1033 "ProductVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=1033 "LegalCopyright" "Copyright (c) 2026 Héctor De Galdo Muñoz (PolyForm Noncommercial 1.0.0)"

; ---------------------------------------------------------------------------
; Modern UI 2 Configuration
; ---------------------------------------------------------------------------
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"

!define MUI_ABORTWARNING
!define MUI_ICON "assets\icon.ico"
!define MUI_UNICON "assets\icon.ico"

; Branding images
!define MUI_WELCOMEFINISHPAGE_BITMAP "assets\welcome.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "assets\welcome.bmp"
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_RIGHT
!define MUI_HEADERIMAGE_BITMAP "assets\header.bmp"
!define MUI_HEADERIMAGE_UNBITMAP "assets\header.bmp"

; Welcome page copy
!define MUI_WELCOMEPAGE_TITLE "Welcome to ${APP_NAME} Setup"
!define MUI_WELCOMEPAGE_TEXT "Every app. Its own channel.$\r$\n$\r$\nThis wizard will install ${APP_NAME} ${APP_VERSION} (native Windows audio mixer with self-contained Windows App SDK runtime) on your computer.$\r$\n$\r$\nIt also offers the unmodified, Microsoft-signed usbip-win2 driver (BSD 2-Clause) for per-channel virtual audio devices.$\r$\n$\r$\nClick Next to continue."

; License page copy
!define MUI_LICENSEPAGE_TEXT_TOP "Please review the PolyForm Noncommercial License 1.0.0 before installing ${APP_NAME}."
!define MUI_LICENSEPAGE_CHECKBOX

; Components page copy
!define MUI_COMPONENTSPAGE_SMALLDESC

; Finish page options
!define MUI_FINISHPAGE_TITLE "${APP_NAME} Setup Complete"
!define MUI_FINISHPAGE_TEXT "${APP_NAME} ${APP_VERSION} has been installed on your computer.$\r$\n$\r$\nThird-party notice: usbip-win2 is distributed unmodified under the BSD 2-Clause License (see THIRD_PARTY_USBIP_BSD2.txt in the install folder)."
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Launch ${APP_NAME}"
!define MUI_FINISHPAGE_LINK "Visit ${APP_NAME} on GitHub"
!define MUI_FINISHPAGE_LINK_LOCATION "${APP_URL}"

; Pages
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${STAGE_DIR}\LICENSE"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

; Uninstaller Pages
!insertmacro MUI_UNPAGE_WELCOME
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_UNPAGE_FINISH

; Languages
!insertmacro MUI_LANGUAGE "English"

; ---------------------------------------------------------------------------
; Initialization
; ---------------------------------------------------------------------------
Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "${APP_NAME} requires 64-bit Windows 10/11 (x64)."
    Abort
  ${EndIf}
  SetRegView 64
FunctionEnd

Function un.onInit
  SetRegView 64
FunctionEnd

; ---------------------------------------------------------------------------
; Installer Sections
; ---------------------------------------------------------------------------
Section "${APP_NAME} Application (required)" SecApp
  SectionIn RO

  ; Close running instance if upgrading/reinstalling
  DetailPrint "Checking for running ${APP_NAME} process..."
  nsExec::ExecToLog 'taskkill /F /IM "${APP_EXE}" /T'

  SetOutPath "$INSTDIR"
  DetailPrint "Installing ${APP_NAME} and self-contained Windows App SDK runtime..."
  File /r "${STAGE_DIR}\app\*.*"

  DetailPrint "Installing license and third-party notices..."
  File "${STAGE_DIR}\LICENSE"
  File "${STAGE_DIR}\THIRD_PARTY_NOTICES.md"
  File "${STAGE_DIR}\THIRD_PARTY_USBIP_BSD2.txt"
  File "${STAGE_DIR}\detach-rustmix-devices.ps1"
  File "assets\icon.ico"

  ; Write uninstaller
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Register Add/Remove Programs entry
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "URLInfoAbout" "${APP_URL}"
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "DisplayIcon" "$INSTDIR\icon.ico"
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKLM "${UNINSTALL_REG_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKLM "${UNINSTALL_REG_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTALL_REG_KEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKLM "${UNINSTALL_REG_KEY}" "EstimatedSize" "$0"

  DetailPrint "${APP_NAME} application files installed."
SectionEnd

Section "Virtual Audio Driver (usbip-win2)" SecUsbip
  DetailPrint "Checking for existing usbip-win2 installation..."
  ${If} ${FileExists} "$PROGRAMFILES64\USBip\usbip.exe"
    DetailPrint "usbip-win2 is already installed at $PROGRAMFILES64\USBip\usbip.exe — skipping."
  ${Else}
    DetailPrint "Extracting unmodified signed ${USBIP_INSTALLER} (BSD 2-Clause)..."
    SetOutPath "$PLUGINSDIR"
    File "${STAGE_DIR}\vendor\${USBIP_INSTALLER}"
    DetailPrint "Running ${USBIP_INSTALLER} silently..."
    ExecWait '"$PLUGINSDIR\${USBIP_INSTALLER}" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-' $0
    ${If} $0 == 0
      DetailPrint "usbip-win2 installed successfully."
    ${Else}
      DetailPrint "WARNING: ${USBIP_INSTALLER} exited with code $0. You can install usbip-win2 manually later."
      IfSilent +2 0
      MessageBox MB_OK|MB_ICONEXCLAMATION "The usbip-win2 driver installer exited with code $0.$\r$\n${APP_NAME} was installed, but virtual audio devices require usbip-win2."
    ${EndIf}
  ${EndIf}
SectionEnd

Section "Start Menu Shortcuts" SecStartMenu
  DetailPrint "Creating Start Menu shortcuts..."
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\icon.ico" 0
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\Third-Party Notices (usbip-win2 BSD-2).lnk" "$INSTDIR\THIRD_PARTY_USBIP_BSD2.txt"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\icon.ico" 0
SectionEnd

Section "Desktop Shortcut" SecDesktop
  DetailPrint "Creating Desktop shortcut..."
  CreateShortcut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\icon.ico" 0
SectionEnd

Section /o "Launch ${APP_NAME} on Windows Startup" SecAutostart
  DetailPrint "Enabling ${APP_NAME} background tray host autostart for current user..."
  WriteRegStr HKCU "${AUTOSTART_REG_KEY}" "${APP_NAME}" '"$INSTDIR\${APP_EXE}" --background'
SectionEnd

; Component descriptions
!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecApp} "Installs ${APP_NAME}, the self-contained Windows App SDK runtime, license, and third-party notices."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecUsbip} "Installs the unmodified, Microsoft-signed usbip-win2 driver (BSD 2-Clause) required for per-channel virtual audio devices. Skipped if already installed."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecStartMenu} "Adds shortcuts to the Windows Start Menu."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "Adds a shortcut to your Desktop."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecAutostart} "Automatically launches ${APP_NAME} when you sign in to Windows."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ---------------------------------------------------------------------------
; Uninstaller Section
; ---------------------------------------------------------------------------
Section "Uninstall"
  DetailPrint "Stopping ${APP_NAME} if running..."
  nsExec::ExecToLog 'taskkill /F /IM "${APP_EXE}" /T'

  ; Detach ONLY RustMix virtual USB/IP ports (VID 1209, PID 524d-5251). Never --all.
  ${If} ${FileExists} "$INSTDIR\detach-rustmix-devices.ps1"
    DetailPrint "Detaching active ${APP_NAME} virtual audio devices..."
    nsExec::ExecToLog 'powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$INSTDIR\detach-rustmix-devices.ps1"'
  ${EndIf}

  DetailPrint "Removing autostart entry..."
  DeleteRegValue HKCU "${AUTOSTART_REG_KEY}" "${APP_NAME}"

  DetailPrint "Removing shortcuts..."
  Delete "$DESKTOP\${APP_NAME}.lnk"
  RMDir /r "$SMPROGRAMS\${APP_NAME}"

  DetailPrint "Removing Add/Remove Programs registration..."
  DeleteRegKey HKLM "${UNINSTALL_REG_KEY}"

  DetailPrint "Removing ${APP_NAME} files from $INSTDIR..."
  RMDir /r "$INSTDIR"

  DetailPrint "Note: usbip-win2 is a shared system driver and was left installed."
  DetailPrint "${APP_NAME} uninstall complete."
SectionEnd
