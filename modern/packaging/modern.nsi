# SPDX-License-Identifier: Apache-2.0
Unicode true
Name "AITSnap Modern"
OutFile "${SETUP_OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\AITSnap Modern"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ShowInstDetails show
ShowUninstDetails show

Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section "Application"
  SetShellVarContext current
  SetOutPath "$INSTDIR"
  File "/oname=aitsnap-modern.exe" "${PAYLOAD_DIR}\aitsnap-modern.exe"
  File "/oname=README.md" "${PAYLOAD_DIR}\README.md"
  File "/oname=LICENSE.txt" "${PAYLOAD_DIR}\LICENSE.txt"
  File "/oname=THIRD-PARTY-NOTICES.txt" "${PAYLOAD_DIR}\THIRD-PARTY-NOTICES.txt"
  File "/oname=THIRD-PARTY-LICENSES.zip" "${PAYLOAD_DIR}\THIRD-PARTY-LICENSES.zip"
  File "/oname=aitsnap-legacy-import.exe" "${PAYLOAD_DIR}\aitsnap-legacy-import.exe"
  File "/oname=LEGACY-IMPORT.md" "${PAYLOAD_DIR}\LEGACY-IMPORT.md"
  File "/oname=WORD-REPORTS.md" "${PAYLOAD_DIR}\WORD-REPORTS.md"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateDirectory "$SMPROGRAMS\AITSnap Modern"
  CreateShortCut "$SMPROGRAMS\AITSnap Modern\AITSnap Modern.lnk" "$INSTDIR\aitsnap-modern.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\aitsnap-modern" "DisplayName" "AITSnap Modern"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\aitsnap-modern" "DisplayVersion" "0.1.0-rc.2"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\aitsnap-modern" "UninstallString" '"$INSTDIR\Uninstall.exe"'
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  Delete "$INSTDIR\aitsnap-modern.exe"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.txt"
  Delete "$INSTDIR\THIRD-PARTY-LICENSES.zip"
  Delete "$INSTDIR\aitsnap-legacy-import.exe"
  Delete "$INSTDIR\LEGACY-IMPORT.md"
  Delete "$INSTDIR\WORD-REPORTS.md"
  Delete "$INSTDIR\Uninstall.exe"
  Delete "$SMPROGRAMS\AITSnap Modern\AITSnap Modern.lnk"
  RMDir "$SMPROGRAMS\AITSnap Modern"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\aitsnap-modern"
SectionEnd
