; The driver for the phone: WinUSB for Android's accessory mode (driver.ps1 says how
; and why). The installer is a 32-bit program, so the 64-bit PowerShell is asked for
; by its Sysnative name: pnputil exists only there.
; Leaves the script's exit code in $0.
!macro SQUIGL_DRIVER ARGS
  ${If} ${FileExists} "$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe"
    nsExec::ExecToLog '"$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$INSTDIR\driver\driver.ps1" ${ARGS}'
  ${Else}
    nsExec::ExecToLog '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$INSTDIR\driver\driver.ps1" ${ARGS}'
  ${EndIf}
  Pop $0
!macroend

!macro NSIS_HOOK_POSTINSTALL
  Push $0
  DetailPrint "Installing the driver for the phone"
  !insertmacro SQUIGL_DRIVER ""
  ${If} $0 != 0
    DetailPrint "The driver for the phone was not installed (see %ProgramData%\Squigl\driver.log)"
  ${EndIf}
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  Push $0
  DetailPrint "Removing the driver for the phone"
  !insertmacro SQUIGL_DRIVER "-Remove"
  Pop $0
!macroend
