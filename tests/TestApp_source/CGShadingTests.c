/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

// Tests for CGFunction, CGShading and CGContextDrawShading.
//
// A CGShading paints a colour blend whose colours come from a guest-supplied
// CGFunction. Apple's reference:
//   https://developer.apple.com/documentation/coregraphics/cgshading
//   https://developer.apple.com/library/archive/documentation/GraphicsImaging/Conceptual/drawingwithquartz2d/dq_shadings/dq_shadings.html

#include "system_headers.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// `CGFunction.h`

typedef struct _CGFunction *CGFunctionRef;

typedef void (*CGFunctionEvaluateCallback)(void *info, const CGFloat *in,
                                           CGFloat *out);
typedef void (*CGFunctionReleaseInfoCallback)(void *info);

struct CGFunctionCallbacks {
  unsigned int version;
  CGFunctionEvaluateCallback evaluate;
  CGFunctionReleaseInfoCallback releaseInfo;
};

CGFunctionRef CGFunctionCreate(void *info, size_t domainDimension,
                               const CGFloat *domain, size_t rangeDimension,
                               const CGFloat *range,
                               const struct CGFunctionCallbacks *callbacks);
void CGFunctionRelease(CGFunctionRef function);

// `CGShading.h`

typedef struct _CGShading *CGShadingRef;

CGShadingRef CGShadingCreateAxial(CGColorSpaceRef space, CGPoint start,
                                  CGPoint end, CGFunctionRef function,
                                  bool extendStart, bool extendEnd);
CGShadingRef CGShadingCreateRadial(CGColorSpaceRef space, CGPoint start,
                                   CGFloat startRadius, CGPoint end,
                                   CGFloat endRadius, CGFunctionRef function,
                                   bool extendStart, bool extendEnd);
void CGShadingRelease(CGShadingRef shading);

// `CGContext.h` / `CGBitmapContext.h`

void CGContextDrawShading(CGContextRef c, CGShadingRef shading);
void *CGBitmapContextGetData(CGContextRef c);
size_t CGBitmapContextGetBytesPerRow(CGContextRef c);
CGColorSpaceRef CGColorSpaceCreateDeviceGray(void);

#define SHADING_WIDTH 16
#define SHADING_HEIGHT 4
// The context's origin is its bottom-left corner and the bitmap's first row
// in memory is the top of the image, so user-space y = 2 is stored in row 1
// and the centres of that row's pixels are at y = 2.5.
#define SHADING_ROW 1
#define SHADING_ROW_Y 2.5f

struct shading_state {
  int evaluate_calls;
  int release_calls;
  // Number of outputs the evaluate callback writes.
  int components;
  // Value written to the alpha output, when the function has one.
  CGFloat alpha;
};

// A black-to-white ramp. `components` outputs are written: the colour
// components, plus alpha when `components` is one more than the colour space
// has components.
static void evaluate_ramp(void *info, const CGFloat *in, CGFloat *out) {
  struct shading_state *state = (struct shading_state *)info;
  state->evaluate_calls++;
  CGFloat t = in[0];
  if (t < 0.0f)
    t = 0.0f;
  if (t > 1.0f)
    t = 1.0f;
  out[0] = t;
  if (state->components == 2) {
    // Device gray with alpha.
    out[1] = state->alpha;
    return;
  }
  if (state->components > 1)
    out[1] = t;
  if (state->components > 2)
    out[2] = t;
  if (state->components > 3)
    out[3] = state->alpha;
}

static void release_info(void *info) {
  ((struct shading_state *)info)->release_calls++;
}

static CGFunctionRef make_ramp_function(struct shading_state *state,
                                        int components, CGFloat alpha) {
  CGFloat domain[2] = {0.0f, 1.0f};
  CGFloat range[8] = {0.0f, 1.0f, 0.0f, 1.0f, 0.0f, 1.0f, 0.0f, 1.0f};
  struct CGFunctionCallbacks callbacks = {0, evaluate_ramp, release_info};
  state->evaluate_calls = 0;
  state->release_calls = 0;
  state->components = components;
  state->alpha = alpha;
  return CGFunctionCreate(state, 1, domain, components, range, &callbacks);
}

// Byte `component` (0 = red, 1 = green, 2 = blue, 3 = alpha) of the pixel at
// user-space (x, SHADING_ROW). The context is always 8-bit RGBA.
static int pixel_byte(CGContextRef context, int x, int component) {
  unsigned char *data = (unsigned char *)CGBitmapContextGetData(context);
  size_t bytes_per_row = CGBitmapContextGetBytesPerRow(context);
  return data[SHADING_ROW * bytes_per_row + (size_t)x * 4 + (size_t)component];
}

static int pixel_red(CGContextRef context, int x) {
  return pixel_byte(context, x, 0);
}

// The background painted before each shading: opaque red.
static bool is_background(CGContextRef context, int x) {
  return pixel_byte(context, x, 0) == 255 && pixel_byte(context, x, 1) == 0 &&
         pixel_byte(context, x, 2) == 0;
}

static bool near(int actual, int expected) {
  return actual >= expected - 2 && actual <= expected + 2;
}

// Expected red byte for a ramp parameter of t (0…1).
static int ramp_byte(CGFloat t) { return (int)(t * 255.0f); }

static CGContextRef make_context(CGColorSpaceRef space) {
  return CGBitmapContextCreate(NULL, SHADING_WIDTH, SHADING_HEIGHT, 8, 0, space,
                               kCGImageAlphaPremultipliedLast);
}

static void fill_background(CGContextRef context) {
  CGContextSetRGBFillColor(context, 1.0f, 0.0f, 0.0f, 1.0f);
  CGContextFillRect(context, CGRectMake(0.0f, 0.0f, (CGFloat)SHADING_WIDTH,
                                        (CGFloat)SHADING_HEIGHT));
}

static int test_axial_shading(void) {
  struct shading_state state;
  CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
  CGContextRef context = make_context(space);
  if (context == NULL)
    return -1;

  CGFunctionRef function = make_ramp_function(&state, 4, 1.0f);
  if (function == NULL)
    return -2;
  CGShadingRef shading =
      CGShadingCreateAxial(space, CGPointMake(0.0f, 2.0f),
                           CGPointMake((CGFloat)SHADING_WIDTH, 2.0f), function,
                           false, false);
  if (shading == NULL)
    return -3;

  // Paint a red background so untouched pixels are recognisable.
  fill_background(context);
  CGContextDrawShading(context, shading);

  // The guest function must have been consulted for the colours.
  if (state.evaluate_calls < 2)
    return -4;
  // The parameter is 0 at the start point and 1 at the end point, and pixel
  // centres are half a pixel into the axis.
  for (int x = 0; x < SHADING_WIDTH; x++) {
    CGFloat t = ((CGFloat)x + 0.5f) / (CGFloat)SHADING_WIDTH;
    if (!near(pixel_red(context, x), ramp_byte(t))) {
      printf("axial: x=%d red=%d expected=%d\n", x, pixel_red(context, x),
             ramp_byte(t));
      return -5;
    }
  }

  // The shading retains the function, so the guest's releaseInfo callback
  // only runs once both references are gone, and then exactly once.
  CGFunctionRelease(function);
  if (state.release_calls != 0)
    return -6;
  CGShadingRelease(shading);
  if (state.release_calls != 1)
    return -7;
  CGContextRelease(context);
  CGColorSpaceRelease(space);
  return 0;
}

static int test_axial_extension(void) {
  struct shading_state state;
  CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
  CGContextRef context = make_context(space);
  if (context == NULL)
    return -1;
  CGFunctionRef function = make_ramp_function(&state, 4, 1.0f);
  if (function == NULL)
    return -2;

  fill_background(context);
  // An axis covering only the middle of the bitmap.
  CGShadingRef shading =
      CGShadingCreateAxial(space, CGPointMake(4.0f, 2.0f),
                           CGPointMake(12.0f, 2.0f), function, false, false);
  if (shading == NULL)
    return -3;
  CGContextDrawShading(context, shading);
  CGShadingRelease(shading);
  // Outside the axis nothing is painted.
  if (!is_background(context, 0) || !is_background(context, 3) ||
      !is_background(context, 12) || !is_background(context, 15))
    return -4;
  // Inside it the ramp runs from black to white.
  if (!near(pixel_red(context, 4), ramp_byte(0.5f / 8.0f)) ||
      !near(pixel_red(context, 11), ramp_byte(7.5f / 8.0f)))
    return -5;

  // With both extensions the boundary colours continue indefinitely.
  shading = CGShadingCreateAxial(space, CGPointMake(4.0f, 2.0f),
                                 CGPointMake(12.0f, 2.0f), function, true,
                                 true);
  if (shading == NULL)
    return -6;
  CGContextDrawShading(context, shading);
  CGShadingRelease(shading);
  if (!near(pixel_red(context, 0), 0) || !near(pixel_byte(context, 15, 1), 255))
    return -7;

  CGFunctionRelease(function);
  if (state.release_calls != 1)
    return -8;
  CGContextRelease(context);
  CGColorSpaceRelease(space);
  return 0;
}

static int test_radial_shading(void) {
  struct shading_state state;
  CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
  CGContextRef context = make_context(space);
  if (context == NULL)
    return -1;
  CGFunctionRef function = make_ramp_function(&state, 4, 1.0f);
  if (function == NULL)
    return -2;

  fill_background(context);
  // Two concentric circles centred on the row being inspected: black at the
  // centre, white at radius 6.
  CGShadingRef shading = CGShadingCreateRadial(
      space, CGPointMake(8.0f, SHADING_ROW_Y), 0.0f,
      CGPointMake(8.0f, SHADING_ROW_Y), 6.0f, function, false, false);
  if (shading == NULL)
    return -3;
  CGContextDrawShading(context, shading);
  CGShadingRelease(shading);

  if (state.evaluate_calls < 2)
    return -4;
  // The centre is the start colour, and the colour at distance d is the ramp
  // at d / 6.
  if (!near(pixel_red(context, 8), ramp_byte(0.5f / 6.0f)))
    return -5;
  if (!near(pixel_red(context, 11), ramp_byte(3.5f / 6.0f)))
    return -6;
  if (!near(pixel_byte(context, 13, 1), ramp_byte(5.5f / 6.0f)))
    return -7;
  // Beyond the outer circle nothing is painted.
  if (!is_background(context, 15))
    return -8;

  CGFunctionRelease(function);
  CGContextRelease(context);
  CGColorSpaceRelease(space);
  return 0;
}

static int test_gray_and_opaque_functions(void) {
  struct shading_state state;
  CGColorSpaceRef rgb = CGColorSpaceCreateDeviceRGB();
  CGColorSpaceRef gray = CGColorSpaceCreateDeviceGray();
  CGContextRef context = make_context(rgb);
  if (context == NULL)
    return -1;
  fill_background(context);

  // Device gray has one colour component, so the function's range is
  // (gray, alpha). The shading's colour space decides how the function's
  // output is interpreted, whatever the context's own colour space is.
  CGFunctionRef function = make_ramp_function(&state, 2, 1.0f);
  if (function == NULL)
    return -2;
  CGShadingRef shading =
      CGShadingCreateAxial(gray, CGPointMake(0.0f, 2.0f),
                           CGPointMake((CGFloat)SHADING_WIDTH, 2.0f), function,
                           false, false);
  if (shading == NULL)
    return -3;
  CGContextDrawShading(context, shading);
  CGShadingRelease(shading);
  CGFunctionRelease(function);
  if (!near(pixel_red(context, 0), ramp_byte(0.5f / 16.0f)) ||
      !near(pixel_red(context, 15), ramp_byte(15.5f / 16.0f)))
    return -4;
  // Gray: all three components are equal, and the alpha output is used.
  if (pixel_byte(context, 8, 1) != pixel_byte(context, 8, 0) ||
      pixel_byte(context, 8, 2) != pixel_byte(context, 8, 0))
    return -5;
  if (pixel_byte(context, 8, 3) != 255)
    return -6;

  // A function that doesn't produce an alpha component is opaque.
  function = make_ramp_function(&state, 3, 1.0f);
  if (function == NULL)
    return -7;
  shading = CGShadingCreateAxial(rgb, CGPointMake(0.0f, 2.0f),
                                 CGPointMake((CGFloat)SHADING_WIDTH, 2.0f),
                                 function, false, false);
  if (shading == NULL)
    return -8;
  CGContextDrawShading(context, shading);
  CGShadingRelease(shading);
  CGFunctionRelease(function);
  if (pixel_byte(context, 0, 3) != 255)
    return -9;
  if (!near(pixel_red(context, 8), ramp_byte(8.5f / 16.0f)))
    return -10;

  // An alpha output of zero paints nothing at all.
  fill_background(context);
  function = make_ramp_function(&state, 2, 0.0f);
  if (function == NULL)
    return -11;
  shading = CGShadingCreateAxial(gray, CGPointMake(0.0f, 2.0f),
                                 CGPointMake((CGFloat)SHADING_WIDTH, 2.0f),
                                 function, false, false);
  if (shading == NULL)
    return -12;
  CGContextDrawShading(context, shading);
  CGShadingRelease(shading);
  CGFunctionRelease(function);
  if (!is_background(context, 0) || !is_background(context, 8) ||
      !is_background(context, 15))
    return -13;

  CGColorSpaceRelease(gray);
  CGContextRelease(context);
  CGColorSpaceRelease(rgb);
  return 0;
}

// Apple's headers declare the function, the shading and the result of
// CGShadingCreate* as nullable, and CGShadingRelease/CGFunctionRelease as
// NULL-tolerant. None of these may crash.
static int test_null_arguments(void) {
  struct shading_state state;
  CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
  CGContextRef context = make_context(space);
  if (context == NULL)
    return -1;

  CGFunctionRef function = make_ramp_function(&state, 4, 1.0f);
  if (function == NULL)
    return -2;

  if (CGShadingCreateAxial(space, CGPointMake(0.0f, 0.0f),
                           CGPointMake(1.0f, 1.0f), NULL, false, false) != NULL)
    return -3;
  if (CGShadingCreateRadial(space, CGPointMake(0.0f, 0.0f), 0.0f,
                            CGPointMake(1.0f, 1.0f), 1.0f, NULL, false,
                            false) != NULL)
    return -4;
  // A NULL color space falls back to device RGB rather than crashing.
  CGShadingRef shading =
      CGShadingCreateAxial(NULL, CGPointMake(0.0f, 2.0f),
                           CGPointMake((CGFloat)SHADING_WIDTH, 2.0f), function,
                           false, false);
  if (shading == NULL)
    return -5;
  CGContextDrawShading(context, shading);
  CGShadingRelease(shading);
  if (state.evaluate_calls < 2)
    return -6;

  CGShadingRelease(NULL);
  CGFunctionRelease(NULL);
  CGContextDrawShading(context, NULL);
  CGContextDrawShading(NULL, NULL);
  // A degenerate axis has no direction to vary the colour along.
  shading = CGShadingCreateAxial(space, CGPointMake(2.0f, 2.0f),
                                 CGPointMake(2.0f, 2.0f), function, true, true);
  if (shading == NULL)
    return -7;
  CGContextDrawShading(context, shading);
  CGShadingRelease(shading);

  CGFunctionRelease(function);
  CGContextRelease(context);
  CGColorSpaceRelease(space);
  return 0;
}

int test_CGShading(void) {
  int result = test_axial_shading();
  if (result != 0)
    return result;
  result = test_axial_extension();
  if (result != 0)
    return result;
  result = test_radial_shading();
  if (result != 0)
    return result;
  result = test_gray_and_opaque_functions();
  if (result != 0)
    return result;
  return test_null_arguments();
}
