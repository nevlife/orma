// Fast DDS 2.x reader losses (design 20.15): a reader's sample lost status rising, and its history
// removing a sample the application had not taken. Fast DDS calls these through its PLT, so the
// names below take the calls. The constructors of a reader and its history name them, always:
// the rmw subscription the same thread creates next owns both.
//
// Cyclone DDS 0.10 (20.15.4): each sample a proxy writer's defragmenter completes, by sequence
// number; the model counts the numbers skipped. The defragmenter is named with its writer's topic
// and reliability when made, a reader with its topic, both always. libddsc calls all four through
// its PLT.
#include "orma_preload/intercept.h"
#include "orma_preload/orma_emit.h"

#include <stdint.h>
#include <string.h>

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

// struct nn_rsample_info begins with the sequence number (dds/ddsi/q_radmin.h).
typedef int64_t seqno_t;
enum { DEFRAG_DROP_OLDEST, DEFRAG_DROP_LATEST };
// The topic name in a ddsi_plist_t: its present and aliased words, then the dds_qos_t's
// (dds/ddsi/ddsi_plist.h, ddsi_xqos.h).
#define PLIST_TOPIC_NAME (4 * sizeof(uint64_t))

static __thread const char * proxy_topic __attribute__((tls_model("initial-exec")));

static void endpoint(uintptr_t object, uint32_t kind, const char * topic)
{
  orma_ev_dds_endpoint ev = {.object = object, .kind = kind};
  orma_emit_dds_endpoint(&ev, topic);
}

#define NEW_READER_ARGS                                                                 \
  (uintptr_t rd_out, uintptr_t guid, uintptr_t group, uintptr_t pp, const char * topic, \
   uintptr_t type, uintptr_t qos, uintptr_t rhc, uintptr_t status_cb, uintptr_t arg)

ORMA_EXPORT int32_t ddsi_new_reader NEW_READER_ARGS;
int32_t ddsi_new_reader NEW_READER_ARGS
{
  int32_t(*next) NEW_READER_ARGS = ORMA_NEXT(ddsi_new_reader, NULL, ORMA_EV_DDS_ENDPOINT);
  if (next == NULL) {
    return -1;
  }
  endpoint(0, ORMA_DDS_CYCLONE_READER, topic);
  return next(rd_out, guid, group, pp, topic, type, qos, rhc, status_cb, arg);
}

// The timestamp is a one-word struct, passed as the word.
#define NEW_PROXY_WRITER_ARGS                                                                  \
  (uintptr_t gv, uintptr_t pp, uintptr_t guid, uintptr_t as, const char * plist, uintptr_t dq, \
   uintptr_t evq, int64_t timestamp, seqno_t seq)

ORMA_EXPORT int ddsi_new_proxy_writer NEW_PROXY_WRITER_ARGS;
int ddsi_new_proxy_writer NEW_PROXY_WRITER_ARGS
{
  int(*next) NEW_PROXY_WRITER_ARGS = ORMA_NEXT(ddsi_new_proxy_writer, NULL, ORMA_EV_DDS_ENDPOINT);
  if (next == NULL) {
    return -1;
  }
  memcpy(&proxy_topic, plist + PLIST_TOPIC_NAME, sizeof proxy_topic);
  int r = next(gv, pp, guid, as, plist, dq, evq, timestamp, seq);
  proxy_topic = NULL;
  return r;
}

ORMA_EXPORT void * nn_defrag_new(uintptr_t logcfg, int drop_mode, uint32_t max_samples);
void * nn_defrag_new(uintptr_t logcfg, int drop_mode, uint32_t max_samples)
{
  void * (*next)(uintptr_t, int, uint32_t) = ORMA_NEXT(nn_defrag_new, NULL, ORMA_EV_DDS_ENDPOINT);
  if (next == NULL) {
    return NULL;
  }
  void * defrag = next(logcfg, drop_mode, max_samples);
  // Only a proxy writer's has a topic; the domain's own (SPDP) is made elsewhere.
  if (defrag != NULL && proxy_topic != NULL) {
    endpoint(
      (uintptr_t)defrag,
      drop_mode == DEFRAG_DROP_OLDEST ? ORMA_DDS_CYCLONE_BEST_EFFORT : ORMA_DDS_CYCLONE_RELIABLE,
      proxy_topic);
  }
  return defrag;
}

// A non-null result is a sample complete; a fragment that completes none returns null.
ORMA_EXPORT void * nn_defrag_rsample(void * defrag, void * rdata, const seqno_t * sampleinfo);
void * nn_defrag_rsample(void * defrag, void * rdata, const seqno_t * sampleinfo)
{
  void * (*next)(void *, void *, const seqno_t *) =
    ORMA_NEXT(nn_defrag_rsample, NULL, ORMA_EV_DDS_SAMPLE);
  if (next == NULL) {
    return NULL;
  }
  void * sample = next(defrag, rdata, sampleinfo);
  if (sample != NULL && orma_backend_loss_on()) {
    orma_ev_dds_sample ev = {.object = (uintptr_t)defrag, .seq = (uint64_t)*sampleinfo};
    orma_emit_dds_sample(&ev);
  }
  return sample;
}
