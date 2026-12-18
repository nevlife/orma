// Fast DDS 2.x reader losses (design 20.15): a reader's sample lost status rising, and its history
// removing a sample the application had not taken. Fast DDS calls these through its PLT, so the
// names below take the calls. The constructors of a reader and its history name them, always:
// the rmw subscription the same thread creates next owns both.
#include "orma_preload/intercept.h"
#include "orma_preload/orma_emit.h"

#include <stdint.h>

#define READER_ARGS                                                                      \
  (uintptr_t self, uintptr_t subscriber, uintptr_t type, uintptr_t topic, uintptr_t qos, \
   uintptr_t listener, uintptr_t payload_pool)
// Fast DDS 2.6 (Humble) has no payload pool argument.
#define READER26_ARGS                                                                    \
  (uintptr_t self, uintptr_t subscriber, uintptr_t type, uintptr_t topic, uintptr_t qos, \
   uintptr_t listener)
#define HISTORY_ARGS (uintptr_t self, uintptr_t type, uintptr_t topic, uintptr_t qos)

static void made(uintptr_t object, uint32_t kind)
{
  orma_ev_dds_reader ev = {.object = object, .kind = kind};
  orma_emit_dds_reader(&ev);
}

static void lost(uintptr_t object, uint32_t kind, uint32_t count)
{
  orma_ev_dds_loss ev = {.object = object, .kind = kind, .count = count};
  orma_emit_dds_loss(&ev);
}

// The reader's event goes first: its history's constructor runs inside its own.
#define CONSTRUCTOR(id, symbol, kind, params, args)                                 \
  ORMA_EXPORT void id params __asm__(symbol);                                       \
  void id params                                                                    \
  {                                                                                 \
    void(*next) params =                                                            \
      ORMA_NEXT_BY(void(*) params, symbol, orma_resolve, NULL, ORMA_EV_DDS_READER); \
    if (next == NULL) return;                                                       \
    made(self, kind);                                                               \
    next args;                                                                      \
  }

CONSTRUCTOR(
  fastdds2_reader_c1,
  "_ZN8eprosima7fastdds3dds14DataReaderImplC1EPNS1_14SubscriberImplERKNS1_11TypeSupportEPNS1_"
  "16TopicDescriptionERKNS1_13DataReaderQosEPNS1_18DataReaderListenerESt10shared_ptrINS_8fastrtps4"
  "rtps12IPayloadPoolEE",
  ORMA_DDS_READER, READER_ARGS, (self, subscriber, type, topic, qos, listener, payload_pool))
CONSTRUCTOR(
  fastdds2_reader_c2,
  "_ZN8eprosima7fastdds3dds14DataReaderImplC2EPNS1_14SubscriberImplERKNS1_11TypeSupportEPNS1_"
  "16TopicDescriptionERKNS1_13DataReaderQosEPNS1_18DataReaderListenerESt10shared_ptrINS_8fastrtps4"
  "rtps12IPayloadPoolEE",
  ORMA_DDS_READER, READER_ARGS, (self, subscriber, type, topic, qos, listener, payload_pool))
CONSTRUCTOR(
  fastdds26_reader_c1,
  "_ZN8eprosima7fastdds3dds14DataReaderImplC1EPNS1_14SubscriberImplERKNS1_11TypeSupportEPNS1_"
  "16TopicDescriptionERKNS1_13DataReaderQosEPNS1_18DataReaderListenerE",
  ORMA_DDS_READER, READER26_ARGS, (self, subscriber, type, topic, qos, listener))
CONSTRUCTOR(
  fastdds26_reader_c2,
  "_ZN8eprosima7fastdds3dds14DataReaderImplC2EPNS1_14SubscriberImplERKNS1_11TypeSupportEPNS1_"
  "16TopicDescriptionERKNS1_13DataReaderQosEPNS1_18DataReaderListenerE",
  ORMA_DDS_READER, READER26_ARGS, (self, subscriber, type, topic, qos, listener))
CONSTRUCTOR(
  fastdds2_history_c1,
  "_ZN8eprosima7fastdds3dds6detail17DataReaderHistoryC1ERKNS1_11TypeSupportERKNS1_"
  "16TopicDescriptionERKNS1_13DataReaderQosE",
  ORMA_DDS_HISTORY, HISTORY_ARGS, (self, type, topic, qos))
CONSTRUCTOR(
  fastdds2_history_c2,
  "_ZN8eprosima7fastdds3dds6detail17DataReaderHistoryC2ERKNS1_11TypeSupportERKNS1_"
  "16TopicDescriptionERKNS1_13DataReaderQosE",
  ORMA_DDS_HISTORY, HISTORY_ARGS, (self, type, topic, qos))

#define UPDATE_LOST "_ZN8eprosima7fastdds3dds14DataReaderImpl25update_sample_lost_statusEi"
#define REMOVE_ONE                                                             \
  "_ZN8eprosima7fastdds3dds6detail17DataReaderHistory17remove_change_subEPNS_" \
  "8fastrtps4rtps13Cache"                                                      \
  "Change_tE"

// Returns the status it updated, a reference.
ORMA_EXPORT uintptr_t fastdds2_update_lost(uintptr_t self, int32_t count) __asm__(UPDATE_LOST);
uintptr_t fastdds2_update_lost(uintptr_t self, int32_t count)
{
  uintptr_t (*next)(uintptr_t, int32_t) = ORMA_NEXT_BY(
    uintptr_t(*)(uintptr_t, int32_t), UPDATE_LOST, orma_resolve, NULL, ORMA_EV_DDS_LOSS);
  if (next == NULL) {
    return 0;
  }
  if (count > 0 && orma_backend_loss_on()) {
    lost(self, ORMA_DDS_READER, (uint32_t)count);
  }
  return next(self, count);
}

// The one-argument overload: a KEEP_LAST history full at its depth, a sample past its lifespan,
// or one its instance refused; the take path uses the other.
ORMA_EXPORT uintptr_t fastdds2_remove_one(uintptr_t self, uintptr_t change) __asm__(REMOVE_ONE);
uintptr_t fastdds2_remove_one(uintptr_t self, uintptr_t change)
{
  uintptr_t (*next)(uintptr_t, uintptr_t) = ORMA_NEXT_BY(
    uintptr_t(*)(uintptr_t, uintptr_t), REMOVE_ONE, orma_resolve, NULL, ORMA_EV_DDS_LOSS);
  if (next == NULL) {
    return 0;
  }
  if (orma_backend_loss_on()) {
    lost(self, ORMA_DDS_HISTORY, 1);
  }
  return next(self, change);
}
