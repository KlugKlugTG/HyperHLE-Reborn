#!/bin/bash
# stripes.sh NAME APK : fresh install, run to the paused tutorial, capture
n=$1; apk=$2; o=$GITHUB_WORKSPACE/results/$n; mkdir -p $o; pkg=$(cat pkg); act=$(cat act)
D=/sdcard/Android/data/$pkg/files; echo game.ipa > a.txt
adb uninstall $pkg > /dev/null 2>&1; adb install -r $apk > /dev/null 2>&1
adb shell am start -n $pkg/$act > /dev/null; sleep 10; adb shell am force-stop $pkg
adb shell mkdir -p $D/HyperHLE_apps; adb push -q tom.ipa $D/HyperHLE_apps/game.ipa > /dev/null
adb push -q a.txt $D/HyperHLE_auto_launch.txt > /dev/null
adb shell am start -n $pkg/$act > /dev/null; sleep 32
adb shell input swipe 270 439 270 601 300; sleep 3; adb shell input tap 267 690; sleep 9
adb shell input tap 405 828; sleep 9
for i in 1 2 3; do adb shell input swipe 270 672 270 384 120; sleep 0.6; adb shell input swipe 270 384 270 672 120; sleep 0.6; done
adb shell 'for i in 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25; do screencap -p /data/local/tmp/s$i.png; sleep 0.3; done'
for i in $(seq 10 25); do adb pull -q /data/local/tmp/s$i.png $o/ > /dev/null; done
adb pull -q $D/HyperHLE_log.txt $o/log.txt > /dev/null; adb shell am force-stop $pkg; python3 -I ci-tmp/gp.py 40 $o/log.txt | tee $o/summary.txt
