#include <string.h>
typedef void (*F)(void);
#include <dlfcn.h>
#include <stdio.h>
#include <execinfo.h>
static void nop(void){}
__attribute__((constructor)) static void hi(void){fprintf(stderr,"NODRAW shim loaded\n");}
F glXGetProcAddressARB(const unsigned char*n){
  static F(*r)(const unsigned char*);
  if(!r) r=(F(*)(const unsigned char*))dlsym(dlopen("libGL.so.1",RTLD_NOW|RTLD_GLOBAL),"glXGetProcAddressARB");
  if(!strncmp((const char*)n,"glDrawElements",14)||!strncmp((const char*)n,"glDrawArrays",12)) {static int k;k++;if(k%500==0&&k<6000){void*b[24];int c=backtrace(b,24);backtrace_symbols_fd(b,c,2);}return nop;}
  return r(n);
}
F glXGetProcAddress(const unsigned char*n){return glXGetProcAddressARB(n);}
