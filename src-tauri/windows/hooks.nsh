; TetherDesk NSIS Pre-Install Windows Version Guard
; Enforces 64-bit Windows 10 (Version 1809, Build 17763+) or Windows 11 before installing files.

!macro NSIS_HOOK_PREINSTALL
  ReadRegStr $R8 HKLM "SOFTWARE\Microsoft\Windows NT\CurrentVersion" "CurrentBuildNumber"
  StrCmp $R8 "" _td_win_build_ok
  IntCmp $R8 17763 _td_win_build_ok _td_win_build_unsupported _td_win_build_ok

_td_win_build_unsupported:
  MessageBox MB_ICONSTOP|MB_OK "TetherDesk requires 64-bit Windows 10 (Version 1809, Build 17763 or newer) or Windows 11.$\r$\n$\r$\nDetected Windows Build: $R8"
  Abort

_td_win_build_ok:
!macroend
