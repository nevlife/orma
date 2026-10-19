// Stands in for libarmo_preload.so in LD_PRELOAD: counts the markers and keeps their arguments.
#include <stdint.h>

#define EXPORT __attribute__((visibility("default")))

static uint64_t begins, ends, begin_key, end_key;

EXPORT void armo_span_begin(const char * name)
{
  begins++;
  begin_key = (uint64_t)(uintptr_t)name;
}

EXPORT void armo_span_end(const char * name)
{
  ends++;
  end_key = (uint64_t)(uintptr_t)name;
}

static uint64_t causes, cause_out, cause_in;

EXPORT void armo_cause(const void * out, const void * in)
{
  causes++;
  cause_out = (uint64_t)(uintptr_t)out;
  cause_in = (uint64_t)(uintptr_t)in;
}

EXPORT void fake_shim_causes(uint64_t out[3])
{
  out[0] = causes;
  out[1] = cause_out;
  out[2] = cause_in;
}

EXPORT void fake_shim_read(uint64_t out[4])
{
  out[0] = begins;
  out[1] = ends;
  out[2] = begin_key;
  out[3] = end_key;
}
