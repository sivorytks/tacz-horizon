#!/bin/bash
S=/c/Users/admin/AppData/Local/Temp/claude/s/279427160214/scratchpad
V=/c/Users/admin/AppData/Roaming/horizon-launcher/versions/$(cat $S/curver)
$V/horizon-ctl.exe --socket "$(cygpath -w $S/run/control.json)" "$@"
