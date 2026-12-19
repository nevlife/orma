// Fast DDS 2.x and 3.x reader losses (design 20.15, 20.16.2): a reader's sample lost status rising,
// and its history removing a sample the application had not taken. Fast DDS calls these through its
// PLT, so the names below take the calls. The constructors of a reader and its history name them,
// always: the rmw subscription the same thread creates next owns both.
//
// Cyclone DDS 0.10 (20.15.4): each sample a proxy writer's defragmenter completes, by sequence
// number; the model counts the numbers skipped. The defragmenter is named with its writer's topic
// and reliability when made, a reader with its topic, both always. libddsc calls all four through
// its PLT. Cyclone DDS 11 (20.16.1) hides all but ddsi_new_proxy_writer and gives that another
// signature: its call passes through unread.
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
#define HISTORY3_ARGS \
  (uintptr_t self, uintptr_t type, uintptr_t context, uintptr_t topic, uintptr_t qos)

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
CONSTRUCTOR(
  fastdds3_reader_c1,
  "_ZN8eprosima7fastdds3dds14DataReaderImplC1EPNS1_14SubscriberImplERKNS1_11TypeSupportEPNS1_"
  "16TopicDescriptionERKNS1_13DataReaderQosEPNS1_18DataReaderListenerESt10shared_ptrINS0_4"
  "rtps12IPayloadPoolEE",
  ORMA_DDS_READER, READER_ARGS, (self, subscriber, type, topic, qos, listener, payload_pool))
CONSTRUCTOR(
  fastdds3_reader_c2,
  "_ZN8eprosima7fastdds3dds14DataReaderImplC2EPNS1_14SubscriberImplERKNS1_11TypeSupportEPNS1_"
  "16TopicDescriptionERKNS1_13DataReaderQosEPNS1_18DataReaderListenerESt10shared_ptrINS0_4"
  "rtps12IPayloadPoolEE",
  ORMA_DDS_READER, READER_ARGS, (self, subscriber, type, topic, qos, listener, payload_pool))
CONSTRUCTOR(
  fastdds3_history_c1,
  "_ZN8eprosima7fastdds3dds6detail17DataReaderHistoryC1ERKNS1_11TypeSupportERKSt10shared_ptr"
  "INS1_13TopicDataType7ContextEERKNS1_16TopicDescriptionERKNS1_13DataReaderQosE",
  ORMA_DDS_HISTORY, HISTORY3_ARGS, (self, type, context, topic, qos))
CONSTRUCTOR(
  fastdds3_history_c2,
  "_ZN8eprosima7fastdds3dds6detail17DataReaderHistoryC2ERKNS1_11TypeSupportERKSt10shared_ptr"
  "INS1_13TopicDataType7ContextEERKNS1_16TopicDescriptionERKNS1_13DataReaderQosE",
  ORMA_DDS_HISTORY, HISTORY3_ARGS, (self, type, context, topic, qos))

#define UPDATE_LOST "_ZN8eprosima7fastdds3dds14DataReaderImpl25update_sample_lost_statusEi"

// Returns the status it updated, a reference.
ORMA_EXPORT uintptr_t fastdds_update_lost(uintptr_t self, int32_t count) __asm__(UPDATE_LOST);
uintptr_t fastdds_update_lost(uintptr_t self, int32_t count)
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
#define REMOVE_ONE(id, symbol)                                                           \
  ORMA_EXPORT uintptr_t id(uintptr_t self, uintptr_t change) __asm__(symbol);            \
  uintptr_t id(uintptr_t self, uintptr_t change)                                         \
  {                                                                                      \
    uintptr_t (*next)(uintptr_t, uintptr_t) = ORMA_NEXT_BY(                              \
      uintptr_t(*)(uintptr_t, uintptr_t), symbol, orma_resolve, NULL, ORMA_EV_DDS_LOSS); \
    if (next == NULL) return 0;                                                          \
    if (orma_backend_loss_on()) lost(self, ORMA_DDS_HISTORY, 1);                         \
    return next(self, change);                                                           \
  }

REMOVE_ONE(
  fastdds2_remove_one,
  "_ZN8eprosima7fastdds3dds6detail17DataReaderHistory17remove_change_subEPNS_8fastrtps4rtps13"
  "CacheChange_tE")
REMOVE_ONE(
  fastdds3_remove_one,
  "_ZN8eprosima7fastdds3dds6detail17DataReaderHistory17remove_change_subEPNS0_4rtps13"
  "CacheChange_tE")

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

// Cyclone DDS 11 renamed nn_defrag_* and hides them.
static bool cyclone_010(void)
{
  enum { NOT_ASKED, YES, NO };
  static int known;
  int k = __atomic_load_n(&known, __ATOMIC_RELAXED);
  if (k == NOT_ASKED) {
    k = orma_loaded("nn_defrag_new") ? YES : NO;
    __atomic_store_n(&known, k, __ATOMIC_RELAXED);
    if (k == NO) {
      orma_backend_missing(ORMA_EV_DDS_ENDPOINT);
      orma_backend_missing(ORMA_EV_DDS_SAMPLE);
    }
  }
  return k == YES;
}

// 0.10: (gv, ppguid, guid, as, plist, dqueue, evq, timestamp, seq). 11 puts an out parameter in
// front. Each is one integer word; the timestamp is a one-word struct, passed as the word. 0.10 is
// called with a tenth word too, which a callee of nine does not look at.
#define P10                                                                           \
  uintptr_t a0, uintptr_t a1, uintptr_t a2, uintptr_t a3, uintptr_t a4, uintptr_t a5, \
    uintptr_t a6, uintptr_t a7, uintptr_t a8, uintptr_t a9

ORMA_EXPORT int32_t ddsi_new_proxy_writer(P10);
int32_t ddsi_new_proxy_writer(P10)
{
  int32_t (*next)(P10) = ORMA_NEXT(ddsi_new_proxy_writer, NULL, ORMA_EV_DDS_ENDPOINT);
  if (next == NULL) {
    return -1;
  }
  const bool read = cyclone_010();
  if (read) {
    memcpy((void *)&proxy_topic, (const char *)a4 + PLIST_TOPIC_NAME, sizeof proxy_topic);
  }
  int32_t r = next(a0, a1, a2, a3, a4, a5, a6, a7, a8, a9);
  if (read) {
    proxy_topic = NULL;
  }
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
