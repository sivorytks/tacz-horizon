#!/bin/bash
# usage: start.sh <version-dir-name>
S=/c/Users/admin/AppData/Local/Temp/claude/s/279427160214/scratchpad
V=/c/Users/admin/AppData/Roaming/horizon-launcher/versions/$1
cd $V
./horizon-ctl.exe --socket "$(cygpath -w $S/run/control.json)" quit >/dev/null 2>&1; sleep 2
rm -f $S/run/control.json
export HORIZON_HOME=$(cygpath -w $S/home)
export TACZ_SKIP_BONE="$SKIP"
(./horizon-client.exe --resources "C:/Users/admin/Desktop/Ports/spatial-gui-horizon/resources" --game-dir "$(cygpath -w $S/run)" --home "$(cygpath -w $S/home)" --control --control-socket "$(cygpath -w $S/run/control.json)" --width 1280 --height 720 --world T --creative --seed 4 --offscreen > $S/client.out 2> $S/client.err &)
for i in $(seq 1 60); do sleep 2; [ -f $S/run/control.json ] && ./horizon-ctl.exe --socket "$(cygpath -w $S/run/control.json)" wait-ready 100 >/dev/null 2>&1 && break; done
echo started
