// Cyclone DDS 11's libddsc.so: the out parameter comes first and nn_defrag_new is not there (design
// 20.16.1). 0 when each argument arrived in its place.
#include <stdint.h>

__attribute__((visibility("default"))) int32_t ddsi_new_proxy_writer(
  uintptr_t * proxy_writer, uintptr_t gv, uintptr_t pp, uintptr_t guid, uintptr_t as,
  uintptr_t plist, uintptr_t dq, uintptr_t evq, int64_t timestamp, uint64_t seq)
{
  *proxy_writer = 0xD000;
  return gv == 1 && pp == 2 && guid == 3 && as == 4 && plist == 5 && dq == 6 && evq == 7 &&
             timestamp == 8 && seq == 9
           ? 0
           : -1;
}
