; Files of features that are gone. An update copies over the old version without
; removing anything, and a file left behind also keeps the folder from going when
; protunel is uninstalled. In use, it stays until the next update or uninstall.
!macro REMOVE_OLD_FILES
  ; Process capture, up to 0.14.
  Delete "$INSTDIR\resources\capture_hook.dll"
  Delete "$INSTDIR\capture_hook.dll"
!macroend

; One more page, just before the files are copied: the network service, and the
; plugins of the official library. Tauri's template has no place for pages of our
; own, so this adds it to the page macro that the template uses next.
Var NetworkServiceBox
Var OpenVpnBox
Var FortinetBox
Var InstallNetworkService
Var ChosenPlugins

!macro PLUGIN_BOX VAR ID NAME TOP
  ${NSD_CreateCheckbox} 12u ${TOP} 95% 12u "${NAME}"
  Pop ${VAR}
  ; Going back and forth between pages keeps the choice.
  ${StrLoc} $0 "$ChosenPlugins" "${ID}$\r$\n" ">"
  ${If} $0 != ""
    ${NSD_Check} ${VAR}
  ${EndIf}
  ${If} ${FileExists} "$APPDATA\com.admin.protunel\plugins\${ID}\*.*"
    ${NSD_SetText} ${VAR} "${NAME} (already installed)"
    ${NSD_Uncheck} ${VAR}
    EnableWindow ${VAR} 0
  ${EndIf}
!macroend

!macro PLUGIN_CHOICE VAR ID
  ${NSD_GetState} ${VAR} $0
  ${If} $0 = ${BST_CHECKED}
    StrCpy $ChosenPlugins "$ChosenPlugins${ID}$\r$\n"
  ${EndIf}
!macroend

!macroundef MUI_PAGE_INSTFILES
!macro MUI_PAGE_INSTFILES
  Page custom OptionsPage OptionsPageLeave

  Function OptionsPage
    ; An update must not ask again.
    ${If} $PassiveMode = 1
    ${OrIf} $UpdateMode = 1
      Abort
    ${EndIf}
    !insertmacro MUI_HEADER_TEXT "Options" "Everything here can also be added later in protunel."
    nsDialogs::Create 1018
    Pop $0
    ${If} $0 == error
      Abort
    ${EndIf}

    ${NSD_CreateCheckbox} 0 0 100% 12u "Let every app reach your internal networks (recommended)"
    Pop $NetworkServiceBox
    ${If} $InstallNetworkService != 0
      ${NSD_Check} $NetworkServiceBox
    ${EndIf}
    ${NSD_CreateLabel} 12u 14u 95% 20u "Installs the protunel network service. Windows asks for administrator permission once. Without it, only browsers and apps that use the system proxy can."
    Pop $0

    ${NSD_CreateLabel} 0 46u 100% 10u "VPN plugins"
    Pop $0
    !insertmacro PLUGIN_BOX $OpenVpnBox "openvpn" "OpenVPN" 58u
    !insertmacro PLUGIN_BOX $FortinetBox "fortinet" "FortiGate SSL VPN" 72u
    ${NSD_CreateLabel} 12u 88u 95% 20u "protunel downloads and verifies the plugins you choose when it first starts. This needs an internet connection."
    Pop $0
    nsDialogs::Show
  FunctionEnd

  Function OptionsPageLeave
    ${NSD_GetState} $NetworkServiceBox $InstallNetworkService
    StrCpy $ChosenPlugins ""
    !insertmacro PLUGIN_CHOICE $OpenVpnBox "openvpn"
    !insertmacro PLUGIN_CHOICE $FortinetBox "fortinet"
  FunctionEnd

  ; What Modern UI's own macro does.
  !insertmacro MUI_PAGE_INIT
  !insertmacro MUI_PAGEDECLARATION_INSTFILES
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro REMOVE_OLD_FILES
  ; Empty when the page was not shown: a silent install, or an update.
  ${If} $InstallNetworkService == 1
    DetailPrint "Installing the network service"
    ; Refused or failed, protunel offers it again.
    ExecShellWait "runas" "$INSTDIR\resources\protunel-network-service.exe" "install" SW_HIDE
  ${EndIf}
  ${If} $ChosenPlugins != ""
    ; Read by vpn/plugins.rs when protunel starts.
    CreateDirectory "$APPDATA\com.admin.protunel"
    FileOpen $0 "$APPDATA\com.admin.protunel\setup-plugins.txt" w
    FileWrite $0 "$ChosenPlugins"
    FileClose $0
  ${EndIf}
!macroend

; Tauri's checkbox on the uninstaller's first page only says "application data".
; Say what goes. The template sets its own function for the page; this runs it first.
!macroundef MUI_UNPAGE_CONFIRM
!macro MUI_UNPAGE_CONFIRM
  !define /redef MUI_PAGE_CUSTOMFUNCTION_SHOW un.ConfirmShowWhatGoes
  Function un.ConfirmShowWhatGoes
    Call un.ConfirmShow
    SendMessage $DeleteAppDataCheckbox ${WM_SETTEXT} 0 "STR:Also delete connections, passwords, settings and plugins"
  FunctionEnd

  ; What Modern UI's own macro does.
  !insertmacro MUI_UNPAGE_INIT
  !insertmacro MUI_PAGEDECLARATION_CONFIRM
!macroend

; Sets $0 to the service's program, or to nothing when there is no service or Windows
; has already marked it for removal.
!macro FIND_NETWORK_SERVICE
  ReadRegStr $0 HKLM "SYSTEM\CurrentControlSet\Services\ProtunelNetwork" "ImagePath"
  ReadRegDWORD $1 HKLM "SYSTEM\CurrentControlSet\Services\ProtunelNetwork" "DeleteFlag"
  ${If} $1 = 1
    StrCpy $0 ""
  ${EndIf}
!macroend

; Once protunel's folder is gone nothing is left that could remove the service, so a
; "no" to Windows' question is asked about. Ignore is for people without an administrator.
!macro REMOVE_NETWORK_SERVICE
  !insertmacro FIND_NETWORK_SERVICE
  ${DoWhile} $0 != ""
    ExecShellWait "runas" "$INSTDIR\resources\protunel-network-service.exe" "uninstall" SW_HIDE
    !insertmacro FIND_NETWORK_SERVICE
    ${If} $0 != ""
      MessageBox MB_ABORTRETRYIGNORE|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "The protunel network service is still installed. Removing it needs administrator permission.$\r$\n$\r$\nRetry: ask again.$\r$\nIgnore: uninstall protunel and leave the service on this computer.$\r$\nAbort: keep protunel." IDRETRY +3 IDIGNORE +2
      Abort
      StrCpy $0 ""
    ${EndIf}
  ${Loop}
!macroend

; Removing protunel also removes its network helper (All apps), a service in
; Program Files that only an administrator may touch: Windows asks once. Not
; during an update, and not when nobody is there to answer.
!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro REMOVE_OLD_FILES
  ${If} $UpdateMode <> 1
    ; Closed first (the template asks again and finds nothing running). Then what a
    ; killed protunel left of its proxy goes, and with its box ticked
    ; the passwords in the vault, while the database still lists them.
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
    ; Before anything is deleted, so that stopping here leaves protunel whole.
    ${IfNot} ${Silent}
      !insertmacro REMOVE_NETWORK_SERVICE
    ${EndIf}
    StrCpy $0 ""
    ${If} $DeleteAppDataCheckboxState = 1
      StrCpy $0 "--passwords"
    ${EndIf}
    ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --clean-up $0'
  ${EndIf}
!macroend
