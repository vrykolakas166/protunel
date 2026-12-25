; Files of features that are gone. An update copies over the old version without
; removing anything, and a file left behind also keeps the folder from going when
; protunel is uninstalled. In use, it stays until the next update or uninstall.
!macro REMOVE_OLD_FILES
  ; Process capture, up to 0.14.
  Delete "$INSTDIR\resources\capture_hook.dll"
  Delete "$INSTDIR\capture_hook.dll"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro REMOVE_OLD_FILES
!macroend

; Removing protunel also removes its network helper (All apps), a service in
; Program Files that only an administrator may touch: Windows asks once. Not
; during an update, and not when nobody is there to answer.
!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro REMOVE_OLD_FILES
  ${If} $UpdateMode <> 1
  ${AndIfNot} ${Silent}
    ReadRegStr $0 HKLM "SYSTEM\CurrentControlSet\Services\ProtunelNetwork" "ImagePath"
    ${If} $0 != ""
      ExecShellWait "runas" "$INSTDIR\resources\protunel-network-service.exe" "uninstall" SW_HIDE
    ${EndIf}
  ${EndIf}
!macroend
