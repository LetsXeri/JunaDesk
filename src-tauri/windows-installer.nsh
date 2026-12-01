!macro NSIS_HOOK_POSTINSTALL
  ; Remove the legacy mpv payload after an in-place upgrade.
  ${If} ${FileExists} "$INSTDIR\tools\mpv.exe"
    Delete /REBOOTOK "$INSTDIR\tools\*.dll"
    Delete /REBOOTOK "$INSTDIR\tools\mpv.exe"
  ${EndIf}
  ; Repair the command line left by older installations without changing StartupApproved.
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
  ${If} $0 == "$INSTDIR\${MAINBINARYNAME}.exe --background"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}" '$\"$INSTDIR\${MAINBINARYNAME}.exe$\" --background'
  ${EndIf}
!macroend
