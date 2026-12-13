Unicode true
!include "MUI2.nsh"

Name "gitto ${VERSION}"
OutFile "..\..\dist\gitto-${VERSION}-windows-x86_64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\gitto"
InstallDirRegKey HKCU "Software\gitto" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\gitto-desktop.exe"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Section "gitto" SecMain
  SetOutPath "$INSTDIR"
  File "..\..\target\x86_64-pc-windows-msvc\release\gitto-desktop.exe"
  File "..\..\target\x86_64-pc-windows-msvc\release\gitto.exe"

  WriteUninstaller "$INSTDIR\Uninstall.exe"

  CreateDirectory "$SMPROGRAMS\gitto"
  CreateShortcut "$SMPROGRAMS\gitto\gitto.lnk" "$INSTDIR\gitto-desktop.exe"
  CreateShortcut "$SMPROGRAMS\gitto\Uninstall gitto.lnk" "$INSTDIR\Uninstall.exe"

  WriteRegStr HKCU "Software\gitto" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\gitto" "DisplayName" "gitto"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\gitto" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\gitto" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\gitto" "InstallLocation" "$INSTDIR"
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\gitto" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\gitto" "NoRepair" 1
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\gitto" "DisplayIcon" "$INSTDIR\gitto-desktop.exe"
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\gitto\gitto.lnk"
  Delete "$SMPROGRAMS\gitto\Uninstall gitto.lnk"
  RMDir "$SMPROGRAMS\gitto"

  Delete "$INSTDIR\gitto-desktop.exe"
  Delete "$INSTDIR\gitto.exe"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\gitto"
  DeleteRegKey HKCU "Software\gitto"
SectionEnd
