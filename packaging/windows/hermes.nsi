; Hermes Client — Windows installer (NSIS 3, zlib/libpng license).
;
; Per-user install (no administrator rights): %LOCALAPPDATA%\Programs\Hermes Client, Start menu
; shortcut, uninstaller registered under HKCU.
;
; User data: the launcher keeps its folders next to hermes.exe (data\, config\, cache\ and the
; hermes.toml bootstrap file, see docs/01-architecture.md §5.1), or in the OS folders
; (%LOCALAPPDATA%\HermesClient, %APPDATA%\HermesClient) for older installs / read-only install
; folders. The installer never touches them, and the uninstaller removes only the files it
; installed. It offers to also delete the folders next to hermes.exe (default: No; silent
; uninstalls keep them). Data in the OS folders or a custom folder is never deleted.
;
; Built by scripts/package-windows.ps1, which passes:
;   /DVERSION=0.2.0            SemVer of the release
;   /DVERSION_NUMERIC=0.2.0.0  numeric X.Y.Z.W for the file version resource
;   /DSOURCE_DIR=<dir>         folder with hermes.exe, LICENSE.txt and NOTICE.txt
;   /DOUTFILE=<file>           output setup .exe
;
; Self-update (hermes-update) runs the new installer as `setup.exe /S /RELAUNCH`: silent install
; over the existing copy, then start Hermes again. The running hermes.exe is renamed to
; hermes.exe.old (Windows allows renaming a running executable) and restored if copying the new
; one fails; the launcher deletes hermes.exe.old on its next start.

!ifndef VERSION
  !error "VERSION is not defined (use scripts/package-windows.ps1)"
!endif
!ifndef VERSION_NUMERIC
  !error "VERSION_NUMERIC is not defined"
!endif
!ifndef SOURCE_DIR
  !error "SOURCE_DIR is not defined"
!endif
!ifndef OUTFILE
  !define OUTFILE "HermesClient-${VERSION}-windows-x86_64-setup.exe"
!endif

!define APP_NAME "Hermes Client"
!define APP_EXE "hermes.exe"
!define APP_KEY "HermesClient"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_KEY}"
!define SETTINGS_KEY "Software\${APP_KEY}"
!define ICON "${__FILEDIR__}\..\..\assets\branding\hermes.ico"

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma
RequestExecutionLevel user

Name "${APP_NAME}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "${SETTINGS_KEY}" "InstallDir"
BrandingText "${APP_NAME} ${VERSION}"

VIProductVersion "${VERSION_NUMERIC}"
VIAddVersionKey /LANG=1033 "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=1033 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=1033 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=1033 "FileDescription" "${APP_NAME} installer"
VIAddVersionKey /LANG=1033 "CompanyName" "Hermes Client contributors"
VIAddVersionKey /LANG=1033 "LegalCopyright" "Apache-2.0"

!include "MUI2.nsh"
!include "FileFunc.nsh"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${SOURCE_DIR}\LICENSE.txt"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

; First language is the default; NSIS picks the one matching the Windows display language.
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "PortugueseBR"

LangString MsgCopyFailed ${LANG_ENGLISH} "Could not replace ${APP_EXE}. Close ${APP_NAME} and run the installer again. The previous version was kept."
LangString MsgCopyFailed ${LANG_PORTUGUESEBR} "Não foi possível substituir ${APP_EXE}. Feche o ${APP_NAME} e execute o instalador novamente. A versão anterior foi mantida."
LangString MsgBusy ${LANG_ENGLISH} "${APP_EXE} is in use and could not be moved aside. Close ${APP_NAME} and try again."
LangString MsgBusy ${LANG_PORTUGUESEBR} "${APP_EXE} está em uso e não pôde ser movido. Feche o ${APP_NAME} e tente novamente."
LangString MsgUninstallBusy ${LANG_ENGLISH} "Close ${APP_NAME} before uninstalling it."
LangString MsgUninstallBusy ${LANG_PORTUGUESEBR} "Feche o ${APP_NAME} antes de desinstalá-lo."
LangString MsgDeleteData ${LANG_ENGLISH} "Also delete your instances, worlds, settings and cache stored in $INSTDIR (folders data, config and cache)?$\r$\n$\r$\nThis cannot be undone. Choose No to keep them for a future install."
LangString MsgDeleteData ${LANG_PORTUGUESEBR} "Excluir também suas instâncias, mundos, configurações e cache guardados em $INSTDIR (pastas data, config e cache)?$\r$\n$\r$\nIsso não pode ser desfeito. Escolha Não para mantê-los para uma instalação futura."

Section "Install"
  SetOutPath "$INSTDIR"

  ; Move the current executable aside (works even while it runs); retry briefly in case an
  ; antivirus or the exiting launcher holds it with an exclusive lock.
  StrCpy $R1 0
  move_old:
    IfFileExists "$INSTDIR\${APP_EXE}" 0 old_moved
    Delete "$INSTDIR\${APP_EXE}.old"
    ClearErrors
    Rename "$INSTDIR\${APP_EXE}" "$INSTDIR\${APP_EXE}.old"
    IfErrors 0 old_moved
    IntOp $R1 $R1 + 1
    IntCmp $R1 60 busy 0 busy
    Sleep 500
    Goto move_old
  busy:
    MessageBox MB_ICONSTOP|MB_OK "$(MsgBusy)" /SD IDOK
    Abort
  old_moved:

  ClearErrors
  File "${SOURCE_DIR}\${APP_EXE}"
  IfErrors 0 exe_copied
    ; Roll back to the previous executable.
    Delete "$INSTDIR\${APP_EXE}"
    Rename "$INSTDIR\${APP_EXE}.old" "$INSTDIR\${APP_EXE}"
    MessageBox MB_ICONSTOP|MB_OK "$(MsgCopyFailed)" /SD IDOK
    Abort
  exe_copied:
  ; Fails harmlessly while the previous launcher is still exiting; it cleans up on next start.
  Delete "$INSTDIR\${APP_EXE}.old"

  File "${SOURCE_DIR}\LICENSE.txt"
  File "${SOURCE_DIR}\NOTICE.txt"

  ; `uninstall.exe` next to hermes.exe also tells the launcher it was installed by this installer.
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0

  WriteRegStr HKCU "${SETTINGS_KEY}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Hermes Client contributors"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE},0"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "https://github.com/BrunoMoraes-Z/HermesClient"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" "$0"
SectionEnd

; `/RELAUNCH` (used by the self-update) starts Hermes again after a successful install.
Function .onInstSuccess
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/RELAUNCH" $R1
  IfErrors done
  Exec '"$INSTDIR\${APP_EXE}"'
  done:
FunctionEnd

Section "Uninstall"
  ClearErrors
  Delete "$INSTDIR\${APP_EXE}"
  IfErrors 0 removed
    MessageBox MB_ICONSTOP|MB_OK "$(MsgUninstallBusy)" /SD IDOK
    Abort
  removed:
  ; Only the files this installer put there (never `RMDir /r $INSTDIR`: the user's data lives
  ; next to hermes.exe).
  Delete "$INSTDIR\${APP_EXE}.old"
  Delete "$INSTDIR\${APP_EXE}.new"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\NOTICE.txt"
  Delete "$INSTDIR\uninstall.exe"

  ; Optional: the data folders next to hermes.exe. Asked only when they look like Hermes data
  ; (`data\instances` is created by the launcher on first run); default and silent answer: No.
  IfFileExists "$INSTDIR\data\instances\*.*" 0 keep_data
    MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "$(MsgDeleteData)" /SD IDNO IDYES delete_data
    Goto keep_data
  delete_data:
    RMDir /r "$INSTDIR\data"
    RMDir /r "$INSTDIR\config"
    RMDir /r "$INSTDIR\cache"
    Delete "$INSTDIR\hermes.toml"
  keep_data:

  ; Removed only when empty (kept when the data folders are still there).
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APP_NAME}.lnk"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegKey HKCU "${SETTINGS_KEY}"
SectionEnd
