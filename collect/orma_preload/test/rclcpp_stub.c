// The rclcpp functions the shim catches, in a library that is not librclcpp.so, as one that links
// rclcpp in statically has them. Each wrapper reads at most the first two arguments through.
#include "orma_preload/orma_rclcpp_symbols.h"

#include <stdint.h>

#define EXPORT __attribute__((visibility("default")))

#define DEFINE(id, name, event, n, kind, index)                       \
  EXPORT uintptr_t id(uintptr_t object, uintptr_t arg) __asm__(name); \
  uintptr_t id(uintptr_t object, uintptr_t arg)                       \
  {                                                                   \
    return object + *(const uintptr_t *)arg;                          \
  }

ORMA_RCLCPP_SYMBOLS(DEFINE)

// How many calls did not come back from the definitions above.
EXPORT int stub_run(void)
{
  int wrong = 0;
  const uintptr_t arg = 5;
#define CALL(id, name, event, n, kind, index) wrong += id(2, (uintptr_t) & arg) != 7;
  ORMA_RCLCPP_SYMBOLS(CALL)
  return wrong;
}
