!macro NSIS_HOOK_POSTINSTALL
  IfFileExists "$INSTDIR\helpers\lattice-control.exe" 0 control_blocked
  nsExec::Exec '"$INSTDIR\helpers\lattice-control.exe" --check-network'
  Pop $R0
  StrCmp $R0 "0" 0 control_block
  nsExec::Exec '"$INSTDIR\helpers\lattice-egressd.exe" --check-held'
  Pop $R0
  StrCmp $R0 "0" control_blocked
  control_block:
  ExecShellWait "runas" "$INSTDIR\helpers\lattice-control.exe" "--block-network" SW_HIDE
  control_blocked:
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  StrCmp $UpdateMode "1" control_kept
  IfFileExists "$INSTDIR\helpers\lattice-control.exe" 0 control_kept
  ExecShellWait "runas" "$INSTDIR\helpers\lattice-control.exe" "--allow-network" SW_HIDE
  control_kept:
!macroend
