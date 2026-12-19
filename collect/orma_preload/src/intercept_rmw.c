// The rmw publish and take calls (design 20.13), timed while the header's options ask for it.
// librcl calls them through its PLT into librmw_implementation.so, which passes them to the rmw
// the process loaded; the ros_trace_rmw_publish and ros_trace_rmw_take points lie inside them.
//
// With the loss option a take also records the publication sequence number the rmw gave the message
// (20.16.4); orma-collectd counts the numbers skipped.
//
// The actual QoS (20.16.3): librcl asks the rmw for it, once, for every publisher and subscription
// it makes. What it got is recorded, so the process makes no call more than without orma.
#include "orma_preload/intercept.h"
#include "orma_preload/orma_emit.h"

#include <stdbool.h>
#include <stdint.h>

#define RMW "librmw_implementation.so"
#define RMW_RET_ERROR 1

typedef int32_t rmw_ret_t;

// The front of rmw_qos_profile_t; test/signatures.c holds it to rmw/types.h.
struct orma_rmw_qos
{
  uint32_t history;
  size_t depth;
  uint32_t reliability;
  uint32_t durability;
};

ORMA_EXPORT rmw_ret_t
rmw_publish(const void * publisher, const void * ros_message, void * allocation);
ORMA_EXPORT rmw_ret_t rmw_take_with_info(
  const void * subscription, void * ros_message, bool * taken, void * message_info,
  void * allocation);

// The front of rmw_message_info_t, held to rmw/types.h by test/signatures.c too.
struct orma_message_info
{
  int64_t source_timestamp;
  int64_t received_timestamp;
  uint64_t publication_sequence_number;
  uint64_t reception_sequence_number;
  const char * gid_implementation;
  uint64_t gid[2];
};

static void took(const void * subscription, const struct orma_message_info * info)
{
  const uint64_t seq = info->publication_sequence_number;
  // 0 is what librcl passed in, and all ones RMW_MESSAGE_INFO_SEQUENCE_NUMBER_UNSUPPORTED.
  if (seq == 0 || seq == UINT64_MAX) {
    return;
  }
  orma_ev_rmw_take_seq ev = {
    .rmw_subscription = ORMA_U64(subscription),
    .seq = seq,
    .publisher_0 = info->gid[0],
    .publisher_1 = info->gid[1],
  };
  orma_emit_rmw_take_seq(&ev);
}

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
  const bool timed = orma_backend_rmw_on();
  const bool loss = orma_backend_loss_on();
  if (!timed && !loss) {
    return next(subscription, ros_message, taken, message_info, allocation);
  }
  uint64_t t0 = timed ? orma_now() : 0;
  rmw_ret_t r = next(subscription, ros_message, taken, message_info, allocation);
  const bool got = taken != NULL && *taken;
  if (timed) {
    called(subscription, ORMA_RMW_CALL_TAKE, r, got, t0);
  }
  if (loss && r == 0 && got && message_info != NULL) {
    took(subscription, message_info);
  }
  return r;
}

#define QOS_POINT(name)                                                         \
  ORMA_EXPORT rmw_ret_t name(const void * endpoint, struct orma_rmw_qos * qos); \
  rmw_ret_t name(const void * endpoint, struct orma_rmw_qos * qos)              \
  {                                                                             \
    rmw_ret_t (*next)(const void *, struct orma_rmw_qos *) =                    \
      ORMA_NEXT(name, RMW, ORMA_EV_RMW_QOS);                                    \
    if (next == NULL) return RMW_RET_ERROR;                                     \
    rmw_ret_t r = next(endpoint, qos);                                          \
    if (r == 0) got_qos(endpoint, qos);                                         \
    return r;                                                                   \
  }

static void got_qos(const void * endpoint, const struct orma_rmw_qos * qos)
{
  orma_ev_rmw_qos ev = {
    .rmw_handle = ORMA_U64(endpoint),
    .depth = qos->depth,
    .history = qos->history,
    .reliability = qos->reliability,
    .durability = qos->durability,
  };
  orma_emit_rmw_qos(&ev);
}

QOS_POINT(rmw_publisher_get_actual_qos)
QOS_POINT(rmw_subscription_get_actual_qos)
