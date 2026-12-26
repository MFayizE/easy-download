; Additions to the Windows installer: its look, and the page about the helper programs. Tauri
; includes this file in its own script, right after its own includes and before all pages.

; --- Look -------------------------------------------------------------------------------------
; The colours of src/styles/tokens.css. The pictures come from scripts/installer-art.mjs. Someone
; who uses a contrast theme of Windows keeps its colours.

!define DECK_INK "0B1220"
!define DECK_PAPER "F5F8FF"
; COLORREF: blue, green, red
!define DECK_COBALT 0xD15F1F
!define DECK_TRACK 0xFFEADF

SetFont "Segoe UI" 9
!define MUI_TEXTCOLOR "${DECK_INK}"
!define MUI_HEADERIMAGE_RIGHT
!define MUI_INSTFILESPAGE_COLORS "${DECK_INK} FFFFFF"
!define MUI_CUSTOMFUNCTION_GUIINIT DeckWindow
!define MUI_CUSTOMFUNCTION_UNGUIINIT un.DeckWindow

!define MUI_WELCOMEPAGE_TITLE "Welcome to Downdeck"
!define MUI_WELCOMEPAGE_TEXT "Fast downloads that go on where they stopped, from your browser or by link.$\r$\n$\r$\nDowndeck is installed for your Windows account only, so no administrator password is needed.$\r$\n$\r$\nClick Next to continue."

; The pages of the toolkit call this macro when they are shown. That is the place for the colours.
!macroundef MUI_PAGE_FUNCTION_CUSTOM
!macro MUI_PAGE_FUNCTION_CUSTOM TYPE
  !ifdef MUI_PAGE_CUSTOMFUNCTION_${TYPE}
    Call "${MUI_PAGE_CUSTOMFUNCTION_${TYPE}}"
    !undef MUI_PAGE_CUSTOMFUNCTION_${TYPE}
  !endif
  !if "${TYPE}" == "SHOW"
    Call ${MUI_PAGE_UNINSTALLER_FUNCPREFIX}DeckPage
  !endif
!macroend

; The page of Tauri for an existing installation has no such place. It sets the focus last.
!undef NSD_SetFocus
!define NSD_SetFocus "!insertmacro DeckSetFocus "
!macro DeckSetFocus CONTROL
  !insertmacro __NSD_SetFocus ${CONTROL}
  Call ${MUI_PAGE_UNINSTALLER_FUNCPREFIX}DeckPage
!macroend

; Installer and uninstaller have separate functions, and so this comes twice.
!macro DECK_LOOK UN END
  Function ${UN}DeckWindow
    ; The font of the titles, for this process only.
    InitPluginsDir
    File "/oname=$PLUGINSDIR\Manrope-Bold.ttf" "${TAURIDIR}\windows\Manrope-Bold.ttf"
    System::Call 'gdi32::AddFontResourceExW(w "$PLUGINSDIR\Manrope-Bold.ttf", i 0x10, p 0)'
    CreateFont $DeckHeaderFont "Manrope" 11 700
    CreateFont $DeckTitleFont "Manrope" 16 700
    SendMessage $mui.Header.Text ${WM_SETFONT} $DeckHeaderFont 0
    ; Two texts, one above the other.
    SendMessage $mui.Branding.Background ${WM_SETTEXT} 0 "STR:${PRODUCTNAME} ${VERSION}"
    SendMessage $mui.Branding.Text ${WM_SETTEXT} 0 "STR:${PRODUCTNAME} ${VERSION}"
    ${If} ${IsHighContrastModeActive}
      Return
    ${EndIf}
    SetCtlColors $HWNDPARENT "" "${DECK_PAPER}"
    SetCtlColors $mui.Branding.Background "52607A" "${DECK_PAPER}"
    SetCtlColors $mui.Branding.Text "52607A" "${DECK_PAPER}"
    SetCtlColors $mui.Button.Next "" "${DECK_PAPER}"
    SetCtlColors $mui.Button.Cancel "" "${DECK_PAPER}"
    SetCtlColors $mui.Button.Back "" "${DECK_PAPER}"
  FunctionEnd

  Function ${UN}DeckPage
    Push $0
    Push $1
    Push $2
    ; The page before may still be there.
    StrCpy $0 0
    ${Do}
      FindWindow $0 "#32770" "" $HWNDPARENT $0
      ${If} $0 = 0
        ${ExitDo}
      ${ElseIf} $0 = $mui.WelcomePage
        SendMessage $mui.WelcomePage.Title ${WM_SETFONT} $DeckTitleFont 0
        ${Continue}
      ${ElseIf} $0 = $mui.FinishPage
        SendMessage $mui.FinishPage.Title ${WM_SETFONT} $DeckTitleFont 0
        ${Continue}
      ${ElseIf} ${IsHighContrastModeActive}
        ${Continue}
      ${EndIf}
      SetCtlColors $0 "" "${DECK_PAPER}"
      StrCpy $1 0
      ${Do}
        FindWindow $1 "" "" $0 $1
        ${If} $1 = 0
          ${ExitDo}
        ${EndIf}
        System::Call 'user32::GetClassNameW(p r1, w .r2, i 64)'
        ${If} $2 == "Edit"
          SetCtlColors $1 "${DECK_INK}" "FFFFFF"
        ${ElseIf} $2 == "msctls_progress32"
          ; A flat bar. Windows takes the colours only without its own theme.
          System::Call 'uxtheme::SetWindowTheme(p r1, w " ", w " ")'
          System::Call 'user32::SetWindowLongW(p r1, i -20, i 0)'
          System::Call 'user32::SetWindowPos(p r1, p 0, i 0, i 0, i 0, i 0, i 0x37)'
          SendMessage $1 0x409 0 ${DECK_COBALT} ; PBM_SETBARCOLOR
          SendMessage $1 0x2001 0 ${DECK_TRACK} ; PBM_SETBKCOLOR
        ${Else}
          SetCtlColors $1 "${DECK_INK}" "${DECK_PAPER}"
        ${EndIf}
      ${Loop}
    ${Loop}
    Pop $2
    Pop $1
    Pop $0
  FunctionEnd

  Function ${END}
    ; Otherwise the font file could not be deleted.
    System::Call 'gdi32::RemoveFontResourceExW(w "$PLUGINSDIR\Manrope-Bold.ttf", i 0x10, p 0)'
  FunctionEnd
!macroend

; --- Helper programs --------------------------------------------------------------------------
; One page more, before the last one: which free helper programs Downdeck shall get. The installer
; does not load them. It notes the choice, and Downdeck loads and checks them when it starts first
; (src/helper_choice.rs). A silent installation shows no page, and then Downdeck asks by itself.

!macro NSIS_HOOK_PREFINISHPAGE
  Var DeckHeaderFont
  Var DeckTitleFont
  Var HelperSites
  Var HelperFfmpeg

  ; The variables of the last page, which comes after this macro.
  !insertmacro MUI_FINISHPAGE_INTERFACE
  !insertmacro DECK_LOOK "" .onGUIEnd
  !insertmacro DECK_LOOK un. un.onGUIEnd

  !define MUI_FINISHPAGE_TITLE "Downdeck is installed"
  !define MUI_FINISHPAGE_TEXT "To take over downloads from your browser, Downdeck needs its extension there. It shows you how when it starts."
  !define MUI_FINISHPAGE_RUN_TEXT "Start Downdeck"

  Page custom HelpersPage HelpersPageLeave

  Function HelpersPage
    ${If} $PassiveMode = 1
      Abort
    ${EndIf}
    ; Somebody who has helpers already changes them in the settings.
    ${If} ${FileExists} "$LOCALAPPDATA\downdeck-data\sidecars\sidecars.json"
      Abort
    ${EndIf}

    !insertmacro MUI_HEADER_TEXT "Add free helpers?" "Downdeck works without them, but not with every video site."
    nsDialogs::Create 1018
    Pop $0
    ${If} $0 == error
      Abort
    ${EndIf}

    ${NSD_CreateLabel} 0 0 100% 26u "These programs are made by others and are not part of this installer. When you tick one, Downdeck downloads it from GitHub when it starts, and checks it before each use."
    Pop $0

    ${NSD_CreateCheckbox} 0 30u 100% 10u "Save videos from sites such as YouTube (about 70 MB)"
    Pop $HelperSites
    ${NSD_CreateLabel} 12u 41u 96% 18u "yt-dlp finds the video. Deno runs the script of the page that yt-dlp needs for it.$\r$\nyt-dlp project: Unlicense, with parts under GPLv3+. Deno Land Inc.: MIT licence."
    Pop $0

    ${NSD_CreateCheckbox} 0 65u 100% 10u "Best video quality, MP3 and cutting (about 83 MB)"
    Pop $HelperFfmpeg
    ${NSD_CreateLabel} 12u 76u 96% 26u "FFmpeg joins picture and sound, which sites send apart for high resolutions. It also turns a finished download into MP3 or MP4, or cuts it.$\r$\nFFmpeg project, built by BtbN: LGPLv2.1+ licence."
    Pop $0

    ${NSD_CreateLabel} 0 110u 100% 18u "With a tick you accept the licence of that program. You can add or remove them at any time in Downdeck: Settings, Browser and video."
    Pop $0
    Call DeckPage
    nsDialogs::Show
  FunctionEnd

  Function HelpersPageLeave
    StrCpy $1 ""
    ${NSD_GetState} $HelperSites $0
    ${If} $0 == ${BST_CHECKED}
      StrCpy $1 "yt-dlp deno"
    ${EndIf}
    ${NSD_GetState} $HelperFfmpeg $0
    ${If} $0 == ${BST_CHECKED}
      StrCpy $1 "$1 ffmpeg"
    ${EndIf}
    ; An empty choice is an answer too: then Downdeck does not ask again.
    WriteRegStr HKCU "${MANUPRODUCTKEY}\Helpers" "" $1
  FunctionEnd
!macroend

; --- Programs that run --------------------------------------------------------------------------
; The daemon goes on when the window is closed, and a browser keeps the connector open. Windows does
; not let anybody write to their files then.

!macro DeckStopDaemon
  ; The application comes first, because it would start the daemon again.
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  ${If} ${FileExists} "$INSTDIR\downdeck-daemon.exe"
    ; It writes everything down and ends. Version 0.1.0 does not know this and answers at once.
    nsExec::Exec /TIMEOUT=20000 '"$INSTDIR\downdeck-daemon.exe" --stop'
    Pop $0
  ${EndIf}
!macroend

; Windows lets a program that runs get another name. The next start of Downdeck deletes it.
!macro DeckMakeRoom NAME
  Delete "$INSTDIR\${NAME}.old"
  ClearErrors
  Delete "$INSTDIR\${NAME}"
  ${If} ${Errors}
    ClearErrors
    Rename "$INSTDIR\${NAME}" "$INSTDIR\${NAME}.old"
    ${If} ${Errors}
      ; The one from the update before runs too.
      Delete "$INSTDIR\${NAME}.older.old"
      Rename "$INSTDIR\${NAME}" "$INSTDIR\${NAME}.older.old"
    ${EndIf}
  ${EndIf}
  ClearErrors
!macroend

; Ends every program that was started from this file.
!macro DeckEndFile NAME
  !insertmacro RestartManager_StartSession $RestartManagerSession
  ${If} $RestartManagerSession != ""
    !insertmacro RestartManager_RegisterFile $RestartManagerSession "$INSTDIR\${NAME}"
    ${If} $0 = 0
      !insertmacro RestartManager_Shutdown $RestartManagerSession
    ${EndIf}
    !insertmacro RestartManager_EndSession $RestartManagerSession
  ${EndIf}
!macroend

; The names of DeckMakeRoom too.
!macro DeckEnd NAME
  !insertmacro DeckEndFile "${NAME}"
  !insertmacro DeckEndFile "${NAME}.old"
  !insertmacro DeckEndFile "${NAME}.older.old"
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro DeckStopDaemon
  !insertmacro DeckMakeRoom "downdeck-daemon.exe"
  !insertmacro DeckMakeRoom "downdeck-native-host.exe"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro DeckStopDaemon
  !insertmacro DeckEnd "downdeck-daemon.exe"
  !insertmacro DeckEnd "downdeck-native-host.exe"
  Delete "$INSTDIR\*.old"
  ; Still there only when Downdeck never started.
  DeleteRegKey HKCU "${MANUPRODUCTKEY}\Helpers"
!macroend
