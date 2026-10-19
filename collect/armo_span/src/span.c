// One address per uprobe: interposable exports are neither inlined nor folded, and the
// nop keeps a linker's identical code folding off them too.
#include "armo_span/span.h"

#include "armo_span/cause.h"

#define SPAN_EXPORT __attribute__((visibility("default"), noinline))

SPAN_EXPORT void armo_span_begin(const char * name)
{
  __asm__ volatile("" : : "r"(name) : "memory");
}

SPAN_EXPORT void armo_span_end(const char * name)
{
  __asm__ volatile("nop" : : "r"(name) : "memory");
}

SPAN_EXPORT void armo_cause(const void * out, const void * in)
{
  __asm__ volatile("nop\n\tnop" : : "r"(out), "r"(in) : "memory");
}

SPAN_EXPORT void armo_cause_take_key(const void * key)
{
  __asm__ volatile("nop\n\tnop\n\tnop" : : "r"(key) : "memory");
}

SPAN_EXPORT void armo_cause_publish_key(const void * key)
{
  __asm__ volatile("nop\n\tnop\n\tnop\n\tnop" : : "r"(key) : "memory");
}
