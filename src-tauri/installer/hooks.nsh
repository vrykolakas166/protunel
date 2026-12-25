; Removing protunel also removes its network helper (All apps), a service in
; Program Files that only an administrator may touch: Windows asks once. Not
; during an update, and not when nobody is there to answer.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
  ${AndIfNot} ${Silent}
    ReadRegStr $0 HKLM "SYSTEM\CurrentControlSet\Services\ProtunelNetwork" "ImagePath"
    ${If} $0 != ""
      ExecShellWait "runas" "$INSTDIR\resources\protunel-network-service.exe" "uninstall" SW_HIDE
    ${EndIf}
  ${EndIf}
!macroend
