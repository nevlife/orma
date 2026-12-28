#define _GNU_SOURCE
#include "orma_preload/intercept.h"
#include "orma_preload/orma_emit.h"

#include <dlfcn.h>
#include <link.h>
#include <stddef.h>

// Objects taken per walk of the loaded list: the caller's thread may have a small stack.
#define CHUNK 32

struct objects
{
  const char * names[CHUNK];
  int skip;
  int seen;
  int n;
};

static int collect(struct dl_phdr_info * info, size_t size, void * arg)
{
  (void)size;
  struct objects * o = arg;
  if (info->dlpi_name[0] == '\0' || o->seen++ < o->skip) {
    return 0;
  }
  if (o->n == CHUNK) {
    return 1;
  }
  o->names[o->n++] = info->dlpi_name;
  return 0;
}

static void * lookup(const char * lib, const char * name)
{
  void * handle = dlopen(lib, RTLD_LAZY | RTLD_NOLOAD);
  if (handle == NULL) {
    return NULL;
  }
  void * f = dlsym(handle, name);
  dlclose(handle);
  return f;
}

// Marks liborma_preload.so and liborma_lttng.so. With both preloaded, each would otherwise bind
// the other's intercept as the original of a function from a library loaded later RTLD_LOCAL,
// and the two would tail-call each other forever.
ORMA_EXPORT const int orma_shim = 1;

// The first loaded object, in load order, that defines `name` and is not an orma shim. Not the
// caller's library: a tail call leaves the caller's caller in the return address. dlopen runs
// after the walk, which holds the loader's list lock.
static void * search_loaded(const char * name)
{
  for (int skip = 0;; skip += CHUNK) {
    struct objects o = {.skip = skip};
    dl_iterate_phdr(collect, &o);
    for (int i = 0; i < o.n; i++) {
      void * f = lookup(o.names[i], name);
      Dl_info at;
      if (f != NULL && dladdr(f, &at) != 0 && lookup(at.dli_fname, "orma_shim") == NULL) {
        return f;
      }
    }
    if (o.n < CHUNK) {
      return NULL;
    }
  }
}

extern const struct orma_next __start_orma_next[];
extern const struct orma_next __stop_orma_next[];

// Binds at load what RTLD_NEXT finds now, so that a first call on a real-time thread does not
// take the loader's lock and allocate in dlsym. What is not loaded yet (Python loads librcl,
// libtracetools and libflux_ffi later, RTLD_LOCAL) still resolves on its first call, which
// also marks what is missing.
__attribute__((constructor)) static void bind_loaded(void)
{
  for (const struct orma_next * e = __start_orma_next; e < __stop_orma_next; e++) {
    void * f = dlsym(RTLD_NEXT, e->name);
    if (f != NULL) {
      __atomic_store_n(e->cache, f, __ATOMIC_RELEASE);
    }
  }
}

void * orma_find(const char * name)
{
  void * f = dlsym(RTLD_NEXT, name);
  return f != NULL ? f : search_loaded(name);
}

bool orma_loaded(const char * name)
{
  return search_loaded(name) != NULL;
}

void * orma_resolve(void ** cache, const char * name, const char * lib, uint16_t event)
{
  void * f = dlsym(RTLD_NEXT, name);
  if (f == NULL && lib != NULL) {
    f = lookup(lib, name);
  }
  if (f == NULL) {
    f = search_loaded(name);
  }
  if (f == NULL) {
    orma_backend_missing(event);
    f = ORMA_MISSING;
  }
  __atomic_store_n(cache, f, __ATOMIC_RELEASE);

  static int reported;
  if (!__atomic_exchange_n(&reported, 1, __ATOMIC_RELAXED)) {
    orma_rclcpp_report_unbound();
  }
  return f;
}
