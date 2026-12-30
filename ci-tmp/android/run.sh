#!/bin/bash
# run.sh NAME APK : fresh install, then two launches of the game with input
set -uo pipefail
n=$1; apk=$2; out=$GITHUB_WORKSPACE/results/$n; mkdir -p $out; pkg=$(cat pkg); act=$(cat act)
D=/sdcard/Android/data/$pkg/files
adb uninstall $pkg > /dev/null 2>&1; adb install -r $apk > $out/install.txt 2>&1
adb shell am start -n $pkg/$act > /dev/null; sleep 12; adb shell am force-stop $pkg
adb shell mkdir -p $D/HyperHLE_apps; adb push -q tom.ipa $D/HyperHLE_apps/game.ipa > /dev/null
adb exec-out screencap -p > $out/picker.png
threads() { # per-thread CPU ticks, allowed CPUs and names
  adb shell "p=\$(pidof $pkg); for t in /proc/\$p/task/*; do echo \"\$(cat \$t/schedstat | cut -d' ' -f1) \$(grep Cpus_allowed_list \$t/status | tr -s '\t ' ' ') \$(cat \$t/comm) \${t##*/}\"; done"
}
down() { adb shell input swipe $((W/2)) $((H*4/10)) $((W/2)) $((H*7/10)) 120; }
swipe() { adb shell input swipe $((W/2)) $((H*7/10)) $((W/2)) $((H*4/10)) 120; }
W=540 H=960
for l in 1 2; do
  o=$out/launch$l; mkdir -p $o
  echo game.ipa > a.txt; adb push -q a.txt $D/HyperHLE_auto_launch.txt > /dev/null
  adb shell rm -f $D/HyperHLE_log.txt; adb logcat -c
  adb shell am start -n $pkg/$act > /dev/null
  for i in $(seq 1 7); do sleep 5; adb exec-out screencap -p > $o/load-$((i*5)).png; done
  # The game's picture is 540x810 at y=75: choose a year, OK, then Go.
  adb shell input swipe 270 439 270 601 300; sleep 3; adb shell input tap 267 690; sleep 9
  adb exec-out screencap -p > $o/menu.png; adb shell input tap 405 828; sleep 9; adb exec-out screencap -p > $o/tapped.png
  threads > $o/t0.txt; s=$(date +%s%N)
  if [ $l = 2 ]; then adb shell "simpleperf record -p \$(pidof $pkg) -e cpu-clock -f 800 --duration 8 -o /data/local/tmp/p.data > /dev/null 2>&1; simpleperf report -i /data/local/tmp/p.data --sort comm,dso,symbol 2>/dev/null | head -90" > $o/perf.txt & fi
  for i in $(seq 1 6); do swipe; sleep 0.6; down; sleep 0.6; done
  threads > $o/t1.txt; e=$(date +%s%N); wait
  adb exec-out screencap -p > $o/play.png; sleep 6; adb exec-out screencap -p > $o/end.png
  adb pull -q $D/HyperHLE_log.txt $o/HyperHLE_log.txt > /dev/null; adb logcat -d > $o/logcat.txt
  adb shell am force-stop $pkg; sleep 2
  { echo "== $n launch $l"
    python3 -I - $o/t0.txt $o/t1.txt $((e-s)) <<'P'
import sys
def r(f):
    d={}
    for l in open(f):
        p=l.split()
        if len(p)>4 and p[0].isdigit(): d[p[-1]]=(int(p[0]),p[2],' '.join(p[3:-1]))
    return d
a,b=r(sys.argv[1]),r(sys.argv[2]); w=int(sys.argv[3])
x=sorted(((v[0]-a.get(k,(0,))[0])/w*100,v[1],v[2]) for k,v in b.items())[::-1]
for c,m,n in x[:9]: print('  %5.1f%% of a core, may use CPUs %s: %s'%(c,m,n))
P
    python3 -I ci-tmp/gp.py 48 $o/HyperHLE_log.txt | cut -d' ' -f2-
    python3 -I ci-tmp/tl.py $o/HyperHLE_log.txt | tail -1 | cut -c1-700
    grep -aE "Shader (warmup|cache)|Driver info|CPU affinity|FPS,|Slow frame|bundled ANGLE|panick" $o/HyperHLE_log.txt | sort -u | cut -c1-230 | tail -45
  } | tee -a $out/summary.txt
done
adb shell ls -la $D | grep -a shader_cache | tee -a $out/summary.txt; true
# 1798626669
