/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#include <CoreFoundation/CFBitVector.h>

// https://github.com/apple-oss-distributions/CF/blob/CF-550.42/CFBitVector.c
int test_CFBitVector_operations(void) {
  UInt8 input[] = {0xa5, 0xff};
  CFBitVectorRef original = CFBitVectorCreate(NULL, input, 11);
  CFBitVectorRef copy = CFBitVectorCreateCopy(NULL, original);
  CFMutableBitVectorRef edit = CFBitVectorCreateMutableCopy(NULL, 0, original);
  CFMutableBitVectorRef empty = CFBitVectorCreateMutable(NULL, 0);
  int result = -1;
  if (!original || !copy || !edit || !empty)
    goto done;
  input[0] = 0;
  if (CFGetTypeID(original) != CFBitVectorGetTypeID() ||
      CFBitVectorGetCount(original) != 11 || CFBitVectorGetCount(empty) != 0 ||
      !CFEqual(original, copy) || CFHash(original) != CFHash(copy))
    goto done;
  CFBitVectorGetBits(empty, CFRangeMake(0, 0), NULL);
  result = -2;
  if (CFBitVectorGetCountOfBit(original, CFRangeMake(0, 11), 1) != 7 ||
      CFBitVectorGetFirstIndexOfBit(original, CFRangeMake(2, 7), 1) != 2 ||
      CFBitVectorGetLastIndexOfBit(original, CFRangeMake(2, 7), 1) != 8 ||
      CFBitVectorGetFirstIndexOfBit(original, CFRangeMake(11, 0), 1) != -1 ||
      CFBitVectorContainsBit(original, CFRangeMake(8, 3), 0))
    goto done;
  UInt8 extracted[] = {0xff, 0xff};
  CFBitVectorGetBits(original, CFRangeMake(3, 7), extracted);
  if (extracted[0] != 0x2e || extracted[1] != 0xff)
    goto done;
  result = -3;
  CFBitVectorSetBitAtIndex(edit, 0, 0);
  CFBitVectorFlipBitAtIndex(edit, 1);
  CFBitVectorFlipBits(edit, CFRangeMake(6, 3));
  if (CFBitVectorGetBitAtIndex(original, 0) != 1 ||
      CFBitVectorGetBitAtIndex(edit, 0) != 0 ||
      CFBitVectorGetBitAtIndex(edit, 1) != 1 ||
      CFBitVectorGetBitAtIndex(edit, 6) != 1 ||
      CFBitVectorGetBitAtIndex(edit, 8) != 0 || CFEqual(original, edit))
    goto done;
  result = -4;
  CFBitVectorSetBits(edit, CFRangeMake(2, 4), 1);
  if (CFBitVectorGetCountOfBit(edit, CFRangeMake(2, 4), 1) != 4)
    goto done;
  CFBitVectorSetAllBits(edit, 1);
  CFBitVectorSetCount(edit, 3);
  CFBitVectorSetCount(edit, 11);
  if (CFBitVectorGetCountOfBit(edit, CFRangeMake(0, 11), 1) != 3 ||
      CFBitVectorGetCountOfBit(edit, CFRangeMake(0, 11), 0) != 8)
    goto done;
  result = 0;
done:
  if (empty)
    CFRelease(empty);
  if (edit)
    CFRelease(edit);
  if (copy)
    CFRelease(copy);
  if (original)
    CFRelease(original);
  return result;
}
