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
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateDirectory "$SMPROGRAMS\AITSnap Modern"
  CreateShortCut "$SMPROGRAMS\AITSnap Modern\AITSnap Modern.lnk" "$INSTDIR\aitsnap-modern.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\aitsnap-modern" "DisplayName" "AITSnap Modern"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\aitsnap-modern" "DisplayVersion" "0.1.0-rc.1"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\aitsnap-modern" "UninstallString" '"$INSTDIR\Uninstall.exe"'
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  Delete "$INSTDIR\aitsnap-modern.exe"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.txt"
  Delete "$INSTDIR\Uninstall.exe"
  Delete "$SMPROGRAMS\AITSnap Modern\AITSnap Modern.lnk"
  RMDir "$SMPROGRAMS\AITSnap Modern"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\aitsnap-modern"
SectionEnd
