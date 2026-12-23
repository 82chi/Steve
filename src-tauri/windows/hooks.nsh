!macro RequireSteveClosed
  ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    ; Open the existing executable for write access, without writing or truncating it.
    ; Windows refuses this access while the executable is mapped as a running image.
    System::Call 'kernel32::CreateFileW(w "$INSTDIR\${MAINBINARYNAME}.exe", i 0x40000000, i 7, p 0, i 3, i 0x80, p 0) p.r0'
    ${If} $0 P= -1
      SetErrorLevel 2
      Abort "Could not replace Steve. Stop its servers, close Steve, and run setup again."
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r0)'
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro RequireSteveClosed
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro RequireSteveClosed
!macroend
