// The rmw publish and take calls (design 20.13), timed while the header's options ask for it.
// librcl calls them through its PLT into librmw_implementation.so, which passes them to the rmw
// the process loaded.
//
// Every take is recorded at the return of the four take calls librcl makes, on every distro and
// rmw: not at the rmw's rmw_take point, which some rmws skip (20.16.6). Every publish likewise at
// the return of the three publish calls (20.18.1), with the CLOCK_REALTIME interval the rmw's
// source timestamp lies in: not at the rmw's rmw_publish point, which rmw_zenoh 0.10 skips.
//
// With the loss option a take also records the publication sequence number the rmw gave the message
// (20.16.4), or on Cyclone DDS the one the shim read (20.18.2); orma-collectd counts the numbers
// skipped.
//
// The actual QoS (20.16.3): librcl asks the rmw for it, once, for every publisher and subscription
// it makes. What it got is recorded, so the process makes no call more than without orma.
#include "orma_preload/intercept.h"
#include "orma_preload/orma_emit.h"

#include <stdbool.h>
#include <stdint.h>
#include <time.h>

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

static void numbered(const void * subscription, const struct orma_message_info * info);

// What a take call took. `message` is the message, or null for a serialized or dynamic one, whose
// front is no Header.
static void took(
  const void * subscription, const void * message, const void * handle, bool taken,
  const struct orma_message_info * info)
{
  orma_ev_rmw_take ev = {
    .rmw_subscription = ORMA_U64(subscription),
    .message = ORMA_U64(handle),
    .source_timestamp = taken && info != NULL ? info->source_timestamp : 0,
    .stamp = taken ? orma_stamp(message) : 0,
    .taken = taken,
  };
  orma_emit_rmw_take(&ev);
  if (taken && info != NULL && orma_backend_loss_on()) {
    numbered(subscription, info);
  }
}

static void numbered(const void * subscription, const struct orma_message_info * info)
{
  uint64_t seq = info->publication_sequence_number;
  // 0 is what librcl passed in, and all ones RMW_MESSAGE_INFO_SEQUENCE_NUMBER_UNSUPPORTED.
  // rmw_cyclonedds gives none: the shim read the writer's from the sample.
  if (seq == 0 || seq == UINT64_MAX) {
    seq = orma_cyclone_seq;
  }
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

// The rmw's source timestamps are CLOCK_REALTIME: the call's interval is read in it.
static int64_t real_now(void)
{
  struct timespec ts;
  clock_gettime(CLOCK_REALTIME, &ts);
  return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

static void published(
  const void * publisher, const void * message, uint64_t stamp, rmw_ret_t ret, int64_t entry)
{
  const int64_t real = real_now();
  orma_ev_rmw_publish_ret ev = {
    .rmw_publisher = ORMA_U64(publisher),
    .message = ORMA_U64(message),
    .stamp = stamp,
    .real_ns = real,
    .duration_ns = (uint64_t)(real - entry),
    .ret = ret,
  };
  orma_emit_rmw_publish_ret(&ev);
}

rmw_ret_t rmw_publish(const void * publisher, const void * ros_message, void * allocation)
{
  rmw_ret_t (*next)(const void *, const void *, void *) =
    ORMA_NEXT(rmw_publish, RMW, ORMA_EV_RMW_PUBLISH_RET);
  if (next == NULL) {
    return RMW_RET_ERROR;
  }
  if (!orma_backend_armed()) {
    return next(publisher, ros_message, allocation);
  }
  const bool timed = orma_backend_rmw_on();
  const int64_t entry = real_now();
  uint64_t t0 = timed ? orma_now() : 0;
  rmw_ret_t r = next(publisher, ros_message, allocation);
  published(publisher, ros_message, orma_stamp(ros_message), r, entry);
  if (timed) {
    called(publisher, ORMA_RMW_CALL_PUBLISH, r, false, t0);
  }
  return r;
}

// rmw_publish_serialized_message and rmw_publish_loaned_message: (publisher, message, allocation).
// A serialized message has no Header in front.
#define PUBLISH_POINT(name, stamped)                                                           \
  ORMA_EXPORT rmw_ret_t name(const void * publisher, const void * message, void * allocation); \
  rmw_ret_t name(const void * publisher, const void * message, void * allocation)              \
  {                                                                                            \
    rmw_ret_t (*next)(const void *, const void *, void *) =                                    \
      ORMA_NEXT(name, RMW, ORMA_EV_RMW_PUBLISH_RET);                                           \
    if (next == NULL) return RMW_RET_ERROR;                                                    \
    if (!orma_backend_armed()) return next(publisher, message, allocation);                    \
    const int64_t entry = real_now();                                                          \
    rmw_ret_t r = next(publisher, message, allocation);                                        \
    published(publisher, message, (stamped) ? orma_stamp(message) : 0, r, entry);              \
    return r;                                                                                  \
  }

PUBLISH_POINT(rmw_publish_serialized_message, false)
PUBLISH_POINT(rmw_publish_loaned_message, true)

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
  uint64_t t0 = timed ? orma_now() : 0;
  orma_cyclone_seq = 0;
  rmw_ret_t r = next(subscription, ros_message, taken, message_info, allocation);
  if (r == 0 && taken != NULL) {
    took(subscription, ros_message, ros_message, *taken, message_info);
  }
  if (timed) {
    called(subscription, ORMA_RMW_CALL_TAKE, r, taken != NULL && *taken, t0);
  }
  return r;
}

// rmw_take_serialized_message_with_info, rmw_take_dynamic_message_with_info and
// rmw_take_loaned_message_with_info: `message` is the message from the call's second argument.
#define TAKE_POINT(name, message)                                                                 \
  ORMA_EXPORT rmw_ret_t name(                                                                     \
    const void * subscription, void * out, bool * taken, void * message_info, void * allocation); \
  rmw_ret_t name(                                                                                 \
    const void * subscription, void * out, bool * taken, void * message_info, void * allocation)  \
  {                                                                                               \
    rmw_ret_t (*next)(const void *, void *, bool *, void *, void *) =                             \
      ORMA_NEXT(name, RMW, ORMA_EV_RMW_TAKE);                                                     \
    if (next == NULL) return RMW_RET_ERROR;                                                       \
    orma_cyclone_seq = 0;                                                                         \
    rmw_ret_t r = next(subscription, out, taken, message_info, allocation);                       \
    if (r == 0 && taken != NULL) {                                                                \
      const void * m = *taken ? (message) : NULL;                                                 \
      took(subscription, m, *taken ? (m != NULL ? m : out) : NULL, *taken, message_info);         \
    }                                                                                             \
    return r;                                                                                     \
  }

TAKE_POINT(rmw_take_serialized_message_with_info, NULL)
TAKE_POINT(rmw_take_dynamic_message_with_info, NULL)
TAKE_POINT(rmw_take_loaned_message_with_info, *(void **)out)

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
