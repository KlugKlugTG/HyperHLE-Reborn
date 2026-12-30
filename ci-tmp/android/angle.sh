#!/bin/bash
# Build the repository's pinned ANGLE revision for x86_64 Android.
set -euxo pipefail
commit=$(sed -n 's/^angle_commit=//p' dev-scripts/build-native-angle-ci.sh)
git clone -q --depth=1 https://chromium.googlesource.com/chromium/tools/depot_tools.git depot_tools
export PATH="$PWD/depot_tools:$PATH" DEPOT_TOOLS_UPDATE=1
mkdir angle-src && cd angle-src && git init -q
git remote add origin https://chromium.googlesource.com/angle/angle
git fetch -q --depth=1 origin "$commit" && git checkout -q --detach FETCH_HEAD
python3 scripts/bootstrap.py
sed -i '/^target_os/d' .gclient; cat .gclient; echo "target_os = ['android']" >> .gclient
sed -i -e "/'third_party\/dawn'\: /,+3d" -e "/'third_party\/llvm\/src'\: /,+3d" -e "/'third_party\/SwiftShader'\: /,+3d" -e "/'third_party\/VK-GL-CTS\/src'\: /,+3d" DEPS
gclient sync --no-history -f -D -R > ../gclient.log 2>&1 || { tail -40 ../gclient.log; exit 1; }
mkdir -p out/A; cat > out/A/args.gn <<'G'
target_os = "android"
target_cpu = "x64"
is_debug = false
is_component_build = false
symbol_level = 1
angle_build_all = false
angle_build_tests = false
angle_libs_suffix = "_angle"
angle_enable_swiftshader = false
angle_enable_wgpu = false
angle_enable_null = false
angle_has_frame_capture = false
angle_expose_non_conformant_extensions_and_versions = true
use_siso = false
use_remoteexec = false
treat_warnings_as_errors = false
G
gn gen out/A
ninja=$(ls third_party/ninja/ninja || which ninja)
$ninja -C out/A libEGL libGLESv2 libGLESv1_CM | tail -5
mkdir -p ../angle-android; cp out/A/lib*_angle.so ../angle-android/; ls -la ../angle-android
