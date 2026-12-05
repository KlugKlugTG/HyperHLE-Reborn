#!/bin/sh
set -e

PHASE="$1"
if [ "$PHASE" = "--prepare-files" ]; then
    shift

    if [ $# != 0 ]; then
        echo "Error! Unexpected argument"
        exit 1
    fi

    rm -rf new_release
    mkdir new_release

    cp -r ../HyperHLE_dylibs new_release/
    pandoc -s new_release/HyperHLE_dylibs/README.md -o new_release/HyperHLE_dylibs/README.html
    rm new_release/HyperHLE_dylibs/README.md

    cp -r ../HyperHLE_fonts new_release/
    pandoc -s new_release/HyperHLE_fonts/README.md -o new_release/HyperHLE_fonts/README.html
    rm new_release/HyperHLE_fonts/README.md

    mkdir new_release/HyperHLE_apps/
    cp ../HyperHLE_apps/README.txt new_release/HyperHLE_apps/

    pandoc -s ../README.md -o new_release/README.html

    pandoc -s ../CHANGELOG.md -o new_release/CHANGELOG.html

    cp -r gpl-3.0.txt new_release/COPYING.txt

    cp ../OPTIONS_HELP.txt new_release/
    cp ../HyperHLE_default_options.txt new_release/
    cp ../HyperHLE_default_wallpaper.png new_release/
    # HyperHLE_options.txt is intentionally NOT shipped: it is the user's own
    # file, created from the template on first launch (see
    # paths::prepopulate_user_data_dir). Shipping it would overwrite the
    # user's custom options every time they extract a new ZIP over an
    # existing install.
elif [ "$PHASE" = "--create-zip-windows" ] || [ "$PHASE" = "--create-zip-linux" ] || [ "$PHASE" = "--create-zip-macos" ] || [ "$PHASE" = "--create-zip-android" ]; then
    shift

    PATH_TO_BINARY="$1"
    if [ -z "$PATH_TO_BINARY" ]; then
        echo "Error! Path to binary must be provided"
        exit 1
    fi
    shift

    if [ "x$1" != "x-o" ]; then
        echo "Error! -o expected"
        exit 1
    fi
    shift

    OUTPUT_PATH="$1"
    if [ -z "$OUTPUT_PATH" ]; then
        echo "Error! Output path must be provided"
    fi
    shift
    OUTPUT_PATH=$(readlink -f $(dirname "$OUTPUT_PATH"))/$(basename "$OUTPUT_PATH")
    rm -f "$OUTPUT_PATH"

    if [ $# != 0 ]; then
        echo "Error! Unexpected argument"
        exit 1
    fi

    if [ ! -d "new_release" ]; then
        echo "Error! --prepare-files phase must be run first"
        exit 1
    fi

    zip -j "$OUTPUT_PATH" "$PATH_TO_BINARY"

    cd new_release/
    if [ "$PHASE" = "--create-zip-windows" ] || [ "$PHASE" = "--create-zip-linux" ]; then
        # Like Windows, the Linux binary is shipped standalone, so it needs the
        # full set of support files (dylibs, fonts, options) bundled alongside.
        zip -r "$OUTPUT_PATH" *
    else
        zip "$OUTPUT_PATH" CHANGELOG.html COPYING.txt README.html
    fi
else
    echo "Unknown or missing phase."
    echo
    echo "Usage, phase 1:"
    echo
    echo "  ./prepare-release.sh --prepare-files"
    echo
    echo "Usage, phase 2:"
    echo
    echo "  ./prepare-release.sh --create-zip-macos path/to/HyperHLE.dmg -o HyperHLE_vX.Y.Z_macOS_x86_x64.zip"
    echo "  ./prepare-release.sh --create-zip-windows path/to/HyperHLE.exe -o HyperHLE_vX.Y.Z_Windows_x86_64.zip"
    echo "  ./prepare-release.sh --create-zip-linux path/to/HyperHLE -o HyperHLE_vX.Y.Z_Linux_x86_64.zip"
    echo "  ./prepare-release.sh --create-zip-android path/to/HyperHLE.apk -o HyperHLE_vX.Y.Z_Android_AArch64.zip"
    exit 1
fi
