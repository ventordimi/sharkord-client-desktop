!macro NSIS_HOOK_PREFINISHPAGE
  ; its variables are needed below, before the page itself brings them
  !insertmacro MUI_FINISHPAGE_INTERFACE
  !define MUI_PAGE_CUSTOMFUNCTION_SHOW HideShortcutChoice

  Function HideShortcutChoice
    ${If} $NoShortcutMode = 1
      SendMessage $mui.FinishPage.ShowReadme ${BM_SETCHECK} ${BST_UNCHECKED} 0
      ShowWindow $mui.FinishPage.ShowReadme ${SW_HIDE}
    ${EndIf}
  FunctionEnd
!macroend

!macro NSIS_HOOK_PREINSTALL
  ; an update makes no shortcuts, whoever wanted one has it
  ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    StrCpy $NoShortcutMode 1
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; 0.8.0 had it next to the app, now the plugin for Delta Chat brings it
  ; and it ends a moment after the app did
  StrCpy $R9 0
  ${DoWhile} ${FileExists} "$INSTDIR\deltachat-rpc-server.exe"
    Delete "$INSTDIR\deltachat-rpc-server.exe"
    ${IfThen} $R9 >= 25 ${|} ${ExitDo} ${|}
    IntOp $R9 $R9 + 1
    Sleep 200
  ${Loop}
!macroend
