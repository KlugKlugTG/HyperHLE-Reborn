/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#include "system_headers.h"
#include <string.h>

// https://developer.apple.com/library/archive/documentation/GraphicsImaging/Conceptual/drawingwithquartz2d/dq_shadings/dq_shadings.html
typedef struct CGFunction *CGFunctionRef;
typedef struct CGShading *CGShadingRef;
typedef struct {
  unsigned int version;
  void (*evaluate)(void *, const CGFloat *, CGFloat *);
  void (*releaseInfo)(void *);
} CGFunctionCallbacks;
extern CGFunctionRef CGFunctionCreate(void *, size_t, const CGFloat *, size_t,
                                      const CGFloat *, const CGFunctionCallbacks *);
extern void CGFunctionRelease(CGFunctionRef);
extern CGShadingRef CGShadingCreateAxial(CGColorSpaceRef, CGPoint, CGPoint,
                                         CGFunctionRef, bool, bool);
extern void CGShadingRelease(CGShadingRef);
extern CFTypeID CGShadingGetTypeID(void);
extern void CGContextDrawShading(CGContextRef, CGShadingRef);
extern void CGContextSetAlpha(CGContextRef, CGFloat);

static void constant_color(void *info, const CGFloat *in, CGFloat *out) {
  (void)info;
  (void)in;
  out[0] = 1;
  out[1] = 0.5;
  out[2] = 0;
  out[3] = 0.5;
}

int test_CGShading_graphics_state(void) {
  unsigned char pixel[] = {0, 0, 255, 255};
  const unsigned char initial[] = {0, 0, 255, 255};
  const CGFunctionCallbacks callbacks = {0, constant_color, NULL};
  CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
  CGFunctionRef function = CGFunctionCreate(NULL, 1, NULL, 4, NULL, &callbacks);
  CGShadingRef shading = NULL;
  CGContextRef ctx = NULL;
  int result = -1;
  if (!space || !function)
    goto done;
  shading = CGShadingCreateAxial(space, CGPointMake(0, 0), CGPointMake(1, 0),
                                 function, false, false);
  // Explicit big-endian 32-bit components give byte order R,G,B,A.
  ctx = CGBitmapContextCreate(pixel, 1, 1, 8, 4, space,
                              (4U << 12) | kCGImageAlphaPremultipliedLast);
  if (!ctx || !shading)
    goto done;
  if (CGShadingGetTypeID() != CFGetTypeID(shading)) {
    result = -2;
    goto done;
  }
  CGContextSetAlpha(ctx, 0);
  CGContextDrawShading(ctx, shading);
  if (memcmp(pixel, initial, sizeof pixel) != 0) {
    result = -3;
    goto done;
  }
  CGContextSetBlendMode(ctx, (CGBlendMode)17); // kCGBlendModeCopy
  CGContextSetAlpha(ctx, 0.5);
  CGContextDrawShading(ctx, shading);
  // Source and context alpha multiply; stored RGB is premultiplied.
  if (pixel[0] < 62 || pixel[0] > 65 || pixel[1] < 30 || pixel[1] > 33 ||
      pixel[2] != 0 || pixel[3] < 62 || pixel[3] > 65) {
    result = -4;
    goto done;
  }
  CGContextSetAlpha(ctx, 0);
  CGContextDrawShading(ctx, shading);
  result = (pixel[0] || pixel[1] || pixel[2] || pixel[3]) ? -5 : 0;
done:
  if (ctx)
    CGContextRelease(ctx);
  if (shading)
    CGShadingRelease(shading);
  if (function)
    CGFunctionRelease(function);
  if (space)
    CGColorSpaceRelease(space);
  return result;
}
