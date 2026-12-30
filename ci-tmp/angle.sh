#!/bin/bash
# angle.sh NAME FRESH : run through ANGLE -> Vulkan (lavapipe)
W=$GITHUB_WORKSPACE; n=$1; o=$W/results/$n; mkdir -p $o; cwd=$W/cwd-angle; [ "$2" = fresh ] && rm -rf $cwd
mkdir -p $cwd; for x in HyperHLE_dylibs HyperHLE_fonts HyperHLE_default_options.txt; do ln -sfn $W/$x $cwd/$x; done
export VK_DRIVER_FILES=$(ls /usr/share/vulkan/icd.d/lvp*.json | head -1)
export SDL_VIDEO_X11_FORCE_EGL=1 ANGLE_DEFAULT_PLATFORM=vulkan LD_LIBRARY_PATH=$W/angle SDL_VIDEO_EGL_DRIVER=$W/angle/libEGL.so SDL_VIDEO_GL_DRIVER=$W/angle/libGLESv1_CM.so
export TOUCHHLE_FRAME_TIMES=1 ALSOFT_DRIVERS=null SDL_AUDIODRIVER=dummy
U="0.5,0.7>0.5,0.4@0.12"
[ -n "$PERF" ] && ( sleep 40; p=$(pgrep -x HyperHLE | head -1); sudo $PERFEXE record -F 999 -e cpu-clock -g --call-graph fp -o $o/perf.data -p $p -- sleep 10 >/dev/null 2>&1 ) &
timeout 120 python3 dev-scripts/ai-tap-sequence.py $W/tom.ipa --exe $W/exe-head/HyperHLE --cwd $cwd --out $o --step 25:- --step 5:0.75,0.93 --step "6:$U" --step "2:$U" --step "2:$U" --step "2:$U" --final-wait 5 -- --overlay=off --gles-native 2>&1 | tail -3
wait
{ python3 -I ci-tmp/gp.py 25 $o/emulator.log | cut -d' ' -f2-; python3 -I ci-tmp/tl.py $o/emulator.log | tail -1 | cut -c1-600; grep -aE "Shader (warmup|cache)|river info|blob cache|EAGL presenter" $o/emulator.log | sort -u; ls -la $cwd/*.bin; } 2>&1 | tee $o/summary.txt
[ -n "$PERF" ] && { sudo chmod 644 $o/perf.data; sudo $PERFEXE script -i $o/perf.data -F comm,time,ip,sym,dso 2>/dev/null | c++filt | gzip > $o/perf.txt.gz; }; rm -f $o/*.data; true
