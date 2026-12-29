#!/bin/bash
# The installer offers to remove the version that is there before it updates it,
# and has that chosen. This makes "do not uninstall" the choice, which Tauri has
# no setting for: it changes the page that `tauri build` has written, and packs
# the installer again. `scripts/package.sh` runs it.
set -euo pipefail
cd "$(dirname "$0")/.."

folder=${1:?where the release was built}
sources=$folder/nsis/x64

python3 - "$sources" <<'PYTHON'
import re, sys
from pathlib import Path

folder = Path(sys.argv[1])


def change(name, old, new):
    path = folder / name
    text = path.read_bytes().decode()

    if len(re.findall(old, text)) != 1:
        sys.exit(f"{name} is not what it was in the last version of Tauri, look for: {old}")

    path.write_bytes(re.sub(old, lambda _: new, text).encode())


# with the same version the second one is to remove the app, that stays as it is.
# a radio button that gets the focus is chosen with it
change(
    "pages/reinstall.nsh",
    r"\$\{NSD_SetFocus\} \$ReinstallFirstOption",
    """${If} $ReinstallPageCheck <> 2
      ${NSD_SetFocus} $ReinstallFirstOption
    ${Else}
      ${NSD_SetFocus} $ReinstallSecondOption
    ${EndIf}""",
)
change(
    "pages/reinstall.nsh",
    r"\$\{If\} \$ReinstallPageCheck <> 2(?=\s+SendMessage)",
    """${If} $ReinstallPageCheck = 0
    ${AndIf} $VersionCompareResult <> 0
      StrCpy $ReinstallPageCheck 2
    ${EndIf}
    ${If} $ReinstallPageCheck <> 2""",
)
# it advised the opposite
change("Russian.nsh", r" Рекомендуется удалить текущую версию перед установкой\.", "")
change("English.nsh", r" It's recommended that you uninstall the current version before installing\.", "")
PYTHON

makensis -V2 -INPUTCHARSET UTF8 "$sources/installer.nsi"
