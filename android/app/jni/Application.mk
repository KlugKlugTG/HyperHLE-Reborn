# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Parts of this file are derived from SDL 2's Android project template, which
# has a different license. Please see vendor/SDL/LICENSE.txt for details.

# Uncomment this if you're using STL in your project
# You can find more information here:
# https://developer.android.com/ndk/guides/cpp-support
APP_STL := c++_shared

# ABI selection is driven by Gradle's abiFilters so CI can build either
# arm64-v8a (normal release) or an explicitly requested experimental target.

# Min runtime API level
APP_PLATFORM=android-21
