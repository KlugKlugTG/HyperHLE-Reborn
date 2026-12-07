#!/bin/sh
set -e

# Bundles the HyperHLE executable with the basic set of files needed for
# HyperHLE to run (the same ones found in the macOS .app bundle or Android APK).
# This does not prepare a full release.

if [ "$#" -eq 1 ]; then
    PATH_TO_BINARY="$1"
    shift

    rm -rf HyperHLE_linux_bundle
    mkdir HyperHLE_linux_bundle
    cp $PATH_TO_BINARY HyperHLE_linux_bundle/HyperHLE
    cp -r ../HyperHLE_dylibs HyperHLE_linux_bundle/
    cp -r ../HyperHLE_fonts HyperHLE_linux_bundle/
    cp -r ../HyperHLE_default_options.txt HyperHLE_linux_bundle/
    cp ../HyperHLE_default_wallpaper.png HyperHLE_linux_bundle/
else
    echo "Incorrect usage."
    exit 1
fi
