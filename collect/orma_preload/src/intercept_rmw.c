// The rmw publish and take calls (design 20.13), timed while the header's options ask for it.
// librcl calls them through its PLT into librmw_implementation.so, which passes them to the rmw
// the process loaded; the ros_trace_rmw_publish and ros_trace_rmw_take points lie inside them.
#include "orma_preload/intercept.h"
#include "orma_preload/orma_emit.h"

#include <stdbool.h>
#include <stdint.h>

#define RMW "librmw_implementation.so"
#define RMW_RET_ERROR 1

typedef int32_t rmw_ret_t;

ORMA_EXPORT rmw_ret_t
rmw_publish(const void * publisher, const void * ros_message, void * allocation);
ORMA_EXPORT rmw_ret_t rmw_take_with_info(
  const void * subscription, void * ros_message, bool * taken, void * message_info,
  void * allocation);

static void called(const void * handle, uint32_t op, rmw_ret_t ret, bool taken, uint64_t t0)
{
  orma_ev_rmw_call ev = {
    .handle = ORMA_U64(handle),
    .duration_ns = orma_now() - t0,
    .op = op,
    .ret = ret,
    .taken = taken,
  };
  orma_emit_rmw_call(&ev);
}

rmw_ret_t rmw_publish(const void * publisher, const void * ros_message, void * allocation)
{
  rmw_ret_t (*next)(const void *, const void *, void *) =
    ORMA_NEXT(rmw_publish, RMW, ORMA_EV_RMW_CALL);
  if (next == NULL) {
    return RMW_RET_ERROR;
  }
  if (!orma_backend_rmw_on()) {
    return next(publisher, ros_message, allocation);
  }
  uint64_t t0 = orma_now();
  rmw_ret_t r = next(publisher, ros_message, allocation);
  called(publisher, ORMA_RMW_CALL_PUBLISH, r, false, t0);
  return r;
}

rmw_ret_t rmw_take_with_info(
  const void * subscription, void * ros_message, bool * taken, void * message_info,
  void * allocation)
{
  rmw_ret_t (*next)(const void *, void *, bool *, void *, void *) =
    ORMA_NEXT(rmw_take_with_info, RMW, ORMA_EV_RMW_CALL);
  if (next == NULL) {
    return RMW_RET_ERROR;
  }
  if (!orma_backend_rmw_on()) {
    return next(subscription, ros_message, taken, message_info, allocation);
  }
  uint64_t t0 = orma_now();
  rmw_ret_t r = next(subscription, ros_message, taken, message_info, allocation);
  called(subscription, ORMA_RMW_CALL_TAKE, r, taken != NULL && *taken, t0);
  return r;
}
