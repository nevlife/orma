// libarmo_span.so's markers, always caught: spans (design 20.5) and causes (design 21). A span
// name's address is the key that pairs a begin with its end; only the begin carries the name.
#include "armo_preload/armo_emit.h"
#include "armo_preload/intercept.h"

#define SPAN "libarmo_span.so"

ARMO_EXPORT void armo_span_begin(const char * name);
ARMO_EXPORT void armo_span_end(const char * name);

void armo_span_begin(const char * name)
{
  armo_ev_span ev = {.key = ARMO_U64(name)};
  armo_emit_span_begin(&ev, name);
  void (*next)(const char *) = ARMO_NEXT(armo_span_begin, SPAN, ARMO_EV_SPAN_BEGIN);
  if (next != NULL) next(name);
}

void armo_span_end(const char * name)
{
  armo_ev_span ev = {.key = ARMO_U64(name)};
  armo_emit_span_end(&ev);
  void (*next)(const char *) = ARMO_NEXT(armo_span_end, SPAN, ARMO_EV_SPAN_END);
  if (next != NULL) next(name);
}

ARMO_EXPORT void armo_cause(const void * out, const void * in);
ARMO_EXPORT void armo_cause_take_key(const void * key);
ARMO_EXPORT void armo_cause_publish_key(const void * key);

void armo_cause(const void * out, const void * in)
{
  armo_ev_cause ev = {.out = ARMO_U64(out), .input = ARMO_U64(in)};
  armo_emit_cause(&ev);
  void (*next)(const void *, const void *) = ARMO_NEXT(armo_cause, SPAN, ARMO_EV_CAUSE);
  if (next != NULL) next(out, in);
}

void armo_cause_take_key(const void * key)
{
  armo_ev_cause_key ev = {.key = ARMO_U64(key)};
  armo_emit_cause_take_key(&ev);
  void (*next)(const void *) = ARMO_NEXT(armo_cause_take_key, SPAN, ARMO_EV_CAUSE_TAKE_KEY);
  if (next != NULL) next(key);
}

void armo_cause_publish_key(const void * key)
{
  armo_ev_cause_key ev = {.key = ARMO_U64(key)};
  armo_emit_cause_publish_key(&ev);
  void (*next)(const void *) = ARMO_NEXT(armo_cause_publish_key, SPAN, ARMO_EV_CAUSE_PUBLISH_KEY);
  if (next != NULL) next(key);
}
