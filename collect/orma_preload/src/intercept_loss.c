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
#define _GNU_SOURCE
#include "orma_preload/intercept.h"
#include "orma_preload/orma_emit.h"

#include <dlfcn.h>
#include <pthread.h>
#include <stdint.h>
#include <string.h>
#include <sys/mman.h>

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
      orma_backend_absent(ORMA_EV_DDS_ENDPOINT);
      orma_backend_absent(ORMA_EV_DDS_SAMPLE);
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

// Cyclone DDS 0.10 and 11 (design 20.18.2): the writer's sequence number of each sample a remote
// writer sent, taken from the received DATA or DATA_FRAG submessage when the rmw's serdata is made
// from it, and handed to the rmw take that converts it (intercept_rmw.c). librmw_cyclonedds_cpp
// passes its serdata ops table to ddsi_sertype_init* through its PLT; the shim gives libddsc a copy
// whose from_ser, to_ser, to_sample and free first do this. The rdata layout is the installed
// header's, which the rmw's own from_ser reads too (test/signatures.c).
enum { OPS_FROM_SER = 2, OPS_TO_SER = 6, OPS_TO_SAMPLE = 9, OPS_FREE = 12, OPS_WORDS = 17 };
// sizeof(struct nn_rmsg) and sizeof(struct ddsi_rmsg) on LP64: the packet follows it.
#define RMSG_SIZE 48
// RTPS DATA and DATA_FRAG: writerSN (high int32, low uint32) at 16, in host order after receipt.
#define SUBMSG_WRITER_SN 16
// Live serdatas by address, four to a cache line: a miss, as for every published or locally
// delivered serdata, reads one line.
#define SEQ_SETS 16384u
#define SEQ_WAYS 4

struct cyclone_rdata
{
  const unsigned char * rmsg;
  const struct cyclone_rdata * nextfrag;
  uint32_t min, maxp1;
  uint16_t submsg_zoff, payload_zoff, keyhash_zoff;
};

struct seq_slot
{
  uintptr_t serdata;
  uint64_t seq;
};

typedef void * (*from_ser_t)(const void *, int, const struct cyclone_rdata *, size_t);
typedef void (*to_ser_t)(const void *, size_t, size_t, void *);
typedef bool (*to_sample_t)(const void *, void *, void **, void *);
typedef void (*free_t)(void *);

__thread uint64_t orma_cyclone_seq __attribute__((tls_model("initial-exec")));
static const void * const * rmw_ops;
static void * wrapped_ops[OPS_WORDS];
static struct seq_slot * slots;
static bool slots_used;

static struct seq_slot * set_of(uintptr_t serdata)
{
  return &slots[(((serdata >> 4) * 0x9E3779B97F4A7C15ull) >> 50) % SEQ_SETS * SEQ_WAYS];
}

// A full set keeps its four: the sample is taken without a number and its gap counted.
static void seq_put(uintptr_t serdata, uint64_t seq)
{
  struct seq_slot * set = set_of(serdata);
  if (!__atomic_load_n(&slots_used, __ATOMIC_RELAXED)) {
    __atomic_store_n(&slots_used, true, __ATOMIC_RELAXED);
  }
  for (int i = 0; i < SEQ_WAYS; i++) {
    uintptr_t empty = 0;
    if (__atomic_compare_exchange_n(
          &set[i].serdata, &empty, serdata, false, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED)) {
      set[i].seq = seq;
      return;
    }
  }
}

static struct seq_slot * seq_find(uintptr_t serdata)
{
  struct seq_slot * set = set_of(serdata);
  for (int i = 0; i < SEQ_WAYS; i++) {
    if (__atomic_load_n(&set[i].serdata, __ATOMIC_ACQUIRE) == serdata) {
      return &set[i];
    }
  }
  return NULL;
}

static void * cyclone_from_ser(
  const void * type, int kind, const struct cyclone_rdata * frag, size_t size)
{
  void * d = ((from_ser_t)rmw_ops[OPS_FROM_SER])(type, kind, frag, size);
  if (d != NULL && frag->submsg_zoff != 0 && orma_backend_loss_on()) {
    const unsigned char * sn = frag->rmsg + RMSG_SIZE + frag->submsg_zoff + SUBMSG_WRITER_SN;
    uint32_t high, low;
    memcpy(&high, sn, sizeof high);
    memcpy(&low, sn + sizeof high, sizeof low);
    seq_put((uintptr_t)d, (uint64_t)high << 32 | low);
  }
  return d;
}

static void seen(const void * d)
{
  if (!orma_backend_loss_on()) {
    return;
  }
  const struct seq_slot * s = seq_find((uintptr_t)d);
  orma_cyclone_seq = s != NULL ? s->seq : 0;
}

static void cyclone_to_ser(const void * d, size_t off, size_t sz, void * buf)
{
  seen(d);
  ((to_ser_t)rmw_ops[OPS_TO_SER])(d, off, sz, buf);
}

static bool cyclone_to_sample(const void * d, void * sample, void ** bufptr, void * buflim)
{
  seen(d);
  return ((to_sample_t)rmw_ops[OPS_TO_SAMPLE])(d, sample, bufptr, buflim);
}

static void cyclone_free(void * d)
{
  struct seq_slot * s =
    __atomic_load_n(&slots_used, __ATOMIC_RELAXED) ? seq_find((uintptr_t)d) : NULL;
  if (s != NULL) {
    __atomic_store_n(&s->serdata, 0, __ATOMIC_RELEASE);
  }
  ((free_t)rmw_ops[OPS_FREE])(d);
}

// The table libddsc is given for `ops`: the copy if `ops` is the rmw's, else `ops`. 0.10 built
// without iceoryx has 15 entries; 11 and 0.10 with it 17.
static const void * serdata_ops_for(const void * ops)
{
  static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
  Dl_info at;
  if (dladdr(ops, &at) == 0 || strstr(at.dli_fname, "librmw_cyclonedds") == NULL) {
    return ops;
  }
  pthread_mutex_lock(&lock);
  if (rmw_ops == NULL) {
    void * table = mmap(
      NULL, (size_t)SEQ_SETS * SEQ_WAYS * sizeof(struct seq_slot), PROT_READ | PROT_WRITE,
      MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (table != MAP_FAILED) {
      const bool short_ops = cyclone_010() && !orma_loaded("ddsi_serdata_iox_size");
      memcpy((void *)wrapped_ops, ops, (short_ops ? 15 : OPS_WORDS) * sizeof(void *));
      wrapped_ops[OPS_FROM_SER] = (void *)cyclone_from_ser;
      wrapped_ops[OPS_TO_SER] = (void *)cyclone_to_ser;
      wrapped_ops[OPS_TO_SAMPLE] = (void *)cyclone_to_sample;
      wrapped_ops[OPS_FREE] = (void *)cyclone_free;
      slots = table;
      rmw_ops = (const void * const *)ops;
    }
  }
  const void * r = ops == (const void *)rmw_ops ? (const void *)wrapped_ops : ops;
  pthread_mutex_unlock(&lock);
  return r;
}

// ddsi_sertype_init (bool), _flags (uint32_t) and 11's _props (four more words): the serdata ops
// are the fourth argument of each.
#define SERTYPE_ARGS                                                                            \
  (uintptr_t tp, uintptr_t name, uintptr_t sertype_ops, const void * serdata_ops, uintptr_t a4, \
   uintptr_t a5, uintptr_t a6, uintptr_t a7)
#define SERTYPE_INIT(fn)                                                       \
  ORMA_EXPORT void fn SERTYPE_ARGS;                                            \
  void fn SERTYPE_ARGS                                                         \
  {                                                                            \
    void(*next) SERTYPE_ARGS = ORMA_NEXT(fn, NULL, ORMA_EV_RMW_TAKE_SEQ);      \
    if (next == NULL) return;                                                  \
    next(tp, name, sertype_ops, serdata_ops_for(serdata_ops), a4, a5, a6, a7); \
  }

SERTYPE_INIT(ddsi_sertype_init)
SERTYPE_INIT(ddsi_sertype_init_flags)
SERTYPE_INIT(ddsi_sertype_init_props)
