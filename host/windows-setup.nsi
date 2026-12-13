; Build with makensis -DVERSION=x.y.z -DASSET_DIR=<absolute release asset directory>.
Unicode true
RequestExecutionLevel user
ManifestDPIAware true
!include "MUI2.nsh"
!include "x64.nsh"

!define PRODUCT "Meerkat Host"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\MeerkatHost"
Name "${PRODUCT} ${VERSION}"
OutFile "${ASSET_DIR}/Meerkat-Host-${VERSION}-Windows-x64-Setup.exe"
Icon "../desktop/assets/meerkat-app-icon.ico"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${PRODUCT}"
VIAddVersionKey "FileDescription" "Meerkat Host Installer"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Meerkat contributors"
ShowInstDetails show
ShowUninstDetails show
SetCompressor /SOLID lzma

!define MUI_WELCOMEPAGE_TEXT "Install or update Meerkat Host for your Windows account. Setup starts the Host and enables start at login on first installation."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ${IfNot} ${IsNativeAMD64}
    MessageBox MB_ICONSTOP|MB_OK "This installer requires Windows x64." /SD IDOK
    Abort
  ${EndIf}
  SetRegView 64
FunctionEnd

; Show the CLI's error in the wizard and propagate failures in silent mode.
!macro RunHost EXE ARGS
  nsExec::ExecToStack '"${EXE}" ${ARGS}'
  Pop $0
  Pop $1
  DetailPrint "$1"
  ${If} $0 != "0"
    MessageBox MB_ICONSTOP|MB_OK "Meerkat Host could not complete ${ARGS} ($0).$\r$\n$1" /SD IDOK
    SetErrorLevel 1
    Abort
  ${EndIf}
!macroend

Section "Install"
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File /oname=meerkat-host.exe "${ASSET_DIR}/meerkat-host-${VERSION}-x86_64-pc-windows-msvc.exe"
  File /oname=meerkat-hook.exe "${ASSET_DIR}/meerkat-hook-${VERSION}-x86_64-pc-windows-msvc.exe"
  !insertmacro RunHost "$PLUGINSDIR\meerkat-host.exe" "setup"

  ; The CLI owns bin/ and all service data. The wizard owns only its uninstaller.
  ClearErrors
  SetOutPath "$LOCALAPPDATA\Meerkat\host\setup"
  WriteUninstaller "$LOCALAPPDATA\Meerkat\host\setup\Uninstall.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${PRODUCT}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$LOCALAPPDATA\Meerkat\host\setup\Uninstall.exe"'
  ${If} ${Errors}
    MessageBox MB_ICONSTOP|MB_OK "Host is running, but its uninstall entry could not be saved. Run Setup again to repair it." /SD IDOK
    SetErrorLevel 1
    Abort
  ${EndIf}
SectionEnd

Section "Uninstall"
  SetRegView 64
  !insertmacro RunHost "$LOCALAPPDATA\Meerkat\host\bin\meerkat-host.exe" "uninstall-service"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  Delete "$LOCALAPPDATA\Meerkat\host\setup\Uninstall.exe"
  RMDir "$LOCALAPPDATA\Meerkat\host\setup"
SectionEnd
