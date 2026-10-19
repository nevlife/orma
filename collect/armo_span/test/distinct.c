// The markers are functions at distinct addresses in libarmo_span.so: a uprobe on one must not
// fire for another.
#define _GNU_SOURCE
#include "armo_span/cause.h"
#include "armo_span/span.h"

#include <dlfcn.h>
#include <stdio.h>
#include <string.h>

static const char * const names[] = {
  "armo_span_begin", "armo_span_end", "armo_cause", "armo_cause_take_key",
  "armo_cause_publish_key"};
#define N (sizeof names / sizeof names[0])

int main(void)
{
  void * at[N];
  for (size_t i = 0; i < N; i++) {
    at[i] = dlsym(RTLD_DEFAULT, names[i]);
    Dl_info info;
    if (
      at[i] == NULL || dladdr(at[i], &info) == 0 || strcmp(info.dli_sname, names[i]) != 0 ||
      strstr(info.dli_fname, "libarmo_span") == NULL) {
      fprintf(stderr, "%s at %p\n", names[i], at[i]);
      return 1;
    }
    for (size_t j = 0; j < i; j++) {
      if (at[i] == at[j]) {
        fprintf(stderr, "%s and %s share %p\n", names[i], names[j], at[i]);
        return 1;
      }
    }
  }
  armo_span_begin("distinct");
  armo_span_end("distinct");
  armo_cause(names[0], names[1]);
  armo_cause_take_key(names[0]);
  armo_cause_publish_key(names[0]);
  printf("ok\n");
  return 0;
}
