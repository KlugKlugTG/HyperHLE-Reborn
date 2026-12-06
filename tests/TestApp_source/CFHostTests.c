/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

#include <CoreFoundation/CFArray.h>
#include <CoreFoundation/CFData.h>
#include <CoreFoundation/CFStream.h>
#include <CoreFoundation/CFString.h>
#include <arpa/inet.h>
#include <netinet/in.h>

// The common-3.0 SDK does not include CFNetwork/CFHost.h.
// https://developer.apple.com/documentation/cfnetwork/cfhostgetaddressing(_:_:)
// https://developer.apple.com/documentation/cfnetwork/cfhostgetnames(_:_:)
// https://developer.apple.com/documentation/cfnetwork/cfhostcreatecopy(_:_:)
typedef struct __CFHost *CFHostRef;
typedef enum { kCFHostAddresses = 0 } CFHostInfoType;
extern CFHostRef CFHostCreateWithName(CFAllocatorRef, CFStringRef);
extern CFHostRef CFHostCreateWithAddress(CFAllocatorRef, CFDataRef);
extern CFHostRef CFHostCreateCopy(CFAllocatorRef, CFHostRef);
extern Boolean CFHostStartInfoResolution(CFHostRef, CFHostInfoType,
                                         CFStreamError *);
extern CFArrayRef CFHostGetAddressing(CFHostRef, Boolean *);
extern CFArrayRef CFHostGetNames(CFHostRef, Boolean *);

static CFDataRef loopback_address(CFHostRef host) {
  Boolean resolved = false;
  CFArrayRef addresses = CFHostGetAddressing(host, &resolved);
  if (!resolved || !addresses || CFArrayGetCount(addresses) == 0)
    return NULL;
  CFDataRef data = CFArrayGetValueAtIndex(addresses, 0);
  if (!data || CFGetTypeID(data) != CFDataGetTypeID() ||
      CFDataGetLength(data) != sizeof(struct sockaddr_in))
    return NULL;
  const struct sockaddr_in *address =
      (const struct sockaddr_in *)CFDataGetBytePtr(data);
  if (!address || address->sin_family != AF_INET ||
      address->sin_addr.s_addr != htonl(INADDR_LOOPBACK))
    return NULL;
  return data;
}

int test_CFHost_result_ownership(void) {
  CFStringRef name = CFSTR("127.0.0.1");
  CFHostRef host = CFHostCreateWithName(NULL, name);
  if (!host)
    return -1;

  CFHostRef copy = NULL;
  CFHostRef from_address = NULL;
  int result = -2;
  Boolean resolved = true;
  if (CFHostGetAddressing(host, &resolved) || resolved)
    goto done;

  // A numeric loopback address resolves without external DNS.
  result = -3;
  if (!CFHostStartInfoResolution(host, kCFHostAddresses, NULL) ||
      !loopback_address(host))
    goto done;

  result = -4;
  copy = CFHostCreateCopy(NULL, host);
  CFRelease(host);
  host = NULL;
  if (!copy)
    goto done;
  CFDataRef address = loopback_address(copy);
  if (!address)
    goto done;

  result = -5;
  CFArrayRef names = CFHostGetNames(copy, &resolved);
  if (!resolved || !names || CFArrayGetCount(names) != 1 ||
      !CFEqual(CFArrayGetValueAtIndex(names, 0), name))
    goto done;

  result = -6;
  from_address = CFHostCreateWithAddress(NULL, address);
  CFRelease(copy);
  copy = NULL;
  if (!from_address || !loopback_address(from_address))
    goto done;

  result = 0;
done:
  if (from_address)
    CFRelease(from_address);
  if (copy)
    CFRelease(copy);
  if (host)
    CFRelease(host);
  return result;
}
