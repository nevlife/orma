// Stands in for libddsc.so and libfastrtps.so / libfastdds.so: the write functions orma times,
// each recording that it was reached and returning what the real one returns on success (Fast DDS
// 2's DataWriter::write true, its write_w_timestamp and 3's write RETCODE_OK), and both's reader
// constructors and loss calls (design 20.15), and Cyclone's reader, proxy writer and defragmenter
// calls (20.15.4). And for librmw_implementation.so's publish and take where the caller links no
// rmw (orma_lttng's test).
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define STUB __attribute__((visibility("default"), noinline))

static const char * last;

STUB const char * stub_last(void)
{
  return last;
}

#define CYCLONE(name)                                  \
  STUB int32_t name(int32_t writer, const void * data) \
  {                                                    \
    (void)writer, (void)data;                          \
    last = #name;                                      \
    return 0;                                          \
  }

CYCLONE(dds_write)

STUB int32_t dds_write_ts(int32_t writer, const void * data, int64_t timestamp)
{
  (void)writer, (void)data, (void)timestamp;
  last = "dds_write_ts";
  return 0;
}

CYCLONE(dds_writecdr)
CYCLONE(dds_forwardcdr)

#define FASTDDS(id, symbol, ok)                                                        \
  STUB uintptr_t id(uintptr_t self, uintptr_t data, uintptr_t params) __asm__(symbol); \
  uintptr_t id(uintptr_t self, uintptr_t data, uintptr_t params)                       \
  {                                                                                    \
    (void)self, (void)data, (void)params;                                              \
    last = symbol;                                                                     \
    return ok;                                                                         \
  }

FASTDDS(fastdds2_write, "_ZN8eprosima7fastdds3dds10DataWriter5writeEPv", 1)
FASTDDS(
  fastdds2_write_params,
  "_ZN8eprosima7fastdds3dds10DataWriter5writeEPvRNS_8fastrtps4rtps11WriteParamsE", 1)
FASTDDS(fastdds3_write, "_ZN8eprosima7fastdds3dds10DataWriter5writeEPKv", 0)
FASTDDS(
  fastdds3_write_params, "_ZN8eprosima7fastdds3dds10DataWriter5writeEPKvRNS0_4rtps11WriteParamsE",
  0)

#define FASTDDS_TS(id, symbol)                                                              \
  STUB uintptr_t id(                                                                        \
    uintptr_t self, uintptr_t data, uintptr_t handle, uintptr_t timestamp) __asm__(symbol); \
  uintptr_t id(uintptr_t self, uintptr_t data, uintptr_t handle, uintptr_t timestamp)       \
  {                                                                                         \
    (void)self, (void)data, (void)handle, (void)timestamp;                                  \
    last = symbol;                                                                          \
    return 0;                                                                               \
  }

FASTDDS_TS(
  fastdds2_write_ts,
  "_ZN8eprosima7fastdds3dds10DataWriter17write_w_timestampEPvRKNS_8fastrtps4rtps16InstanceHandle_tE"
  "RKNS4_6Time_tE")
FASTDDS_TS(
  fastdds2_write_ts_rtps,
  "_ZN8eprosima7fastdds3dds10DataWriter17write_w_timestampEPvRKNS_8fastrtps4rtps16InstanceHandle_tE"
  "RKNS5_6Time_tE")

STUB int32_t rmw_publish(const void * publisher, const void * ros_message, void * allocation)
{
  (void)publisher, (void)ros_message, (void)allocation;
  last = "rmw_publish";
  return 0;
}

static uint64_t take_seq;

STUB int32_t rmw_take_with_info(
  const void * subscription, void * ros_message, bool * taken, void * message_info,
  void * allocation)
{
  (void)subscription, (void)ros_message, (void)allocation;
  *taken = true;
  // rmw_message_info_t: the source timestamp, the sequence number third, the gid sixth. As
  // rmw_fastrtps 9 can, it took without the rmw_take point.
  if (message_info != NULL) {
    uint64_t * info = message_info;
    info[0] = 77;
    info[2] = ++take_seq;
    info[5] = 0x61;
    info[6] = 0x62;
  }
  last = "rmw_take_with_info";
  return 0;
}

// The front of rmw_qos_profile_t: keep last 5, best effort, transient local.
struct stub_qos
{
  uint32_t history;
  size_t depth;
  uint32_t reliability;
  uint32_t durability;
};

STUB int32_t rmw_subscription_get_actual_qos(const void * subscription, struct stub_qos * qos)
{
  (void)subscription;
  *qos = (struct stub_qos){.history = 1, .depth = 5, .reliability = 2, .durability = 1};
  return 0;
}

#define FASTDDS2_READER                                                                        \
  "_ZN8eprosima7fastdds3dds14DataReaderImplC1EPNS1_14SubscriberImplERKNS1_11TypeSupportEPNS1_" \
  "16TopicDescriptionERKNS1_13DataReaderQosEPNS1_18DataReaderListenerESt10shared_ptrINS_"      \
  "8fastrtps4"                                                                                 \
  "rtps12IPayloadPoolEE"
#define FASTDDS26_READER                                                                       \
  "_ZN8eprosima7fastdds3dds14DataReaderImplC1EPNS1_14SubscriberImplERKNS1_11TypeSupportEPNS1_" \
  "16TopicDescriptionERKNS1_13DataReaderQosEPNS1_18DataReaderListenerE"
#define FASTDDS2_HISTORY                                                            \
  "_ZN8eprosima7fastdds3dds6detail17DataReaderHistoryC1ERKNS1_11TypeSupportERKNS1_" \
  "16TopicDescriptionERKNS1_13DataReaderQosE"
#define FASTDDS3_READER                                                                        \
  "_ZN8eprosima7fastdds3dds14DataReaderImplC1EPNS1_14SubscriberImplERKNS1_11TypeSupportEPNS1_" \
  "16TopicDescriptionERKNS1_13DataReaderQosEPNS1_18DataReaderListenerESt10shared_ptrINS0_4"    \
  "rtps12IPayloadPoolEE"
#define FASTDDS3_HISTORY                                                                      \
  "_ZN8eprosima7fastdds3dds6detail17DataReaderHistoryC1ERKNS1_11TypeSupportERKSt10shared_ptr" \
  "INS1_13TopicDataType7ContextEERKNS1_16TopicDescriptionERKNS1_13DataReaderQosE"
#define FASTDDS3_REMOVE_ONE                                                            \
  "_ZN8eprosima7fastdds3dds6detail17DataReaderHistory17remove_change_subEPNS0_4rtps13" \
  "CacheChange_tE"
#define FASTDDS2_UPDATE_LOST "_ZN8eprosima7fastdds3dds14DataReaderImpl25update_sample_lost_statusEi"
#define FASTDDS2_REMOVE_ONE                                                    \
  "_ZN8eprosima7fastdds3dds6detail17DataReaderHistory17remove_change_subEPNS_" \
  "8fastrtps4rtps13Cache"                                                      \
  "Change_tE"

// The seventh argument of the reader's constructor is on the stack on x86-64.
#define FASTDDS_READER(id, symbol)                                               \
  STUB void id(                                                                  \
    uintptr_t self, uintptr_t s, uintptr_t type, uintptr_t topic, uintptr_t qos, \
    uintptr_t listener, uintptr_t pool) __asm__(symbol);                         \
  void id(                                                                       \
    uintptr_t self, uintptr_t s, uintptr_t type, uintptr_t topic, uintptr_t qos, \
    uintptr_t listener, uintptr_t pool)                                          \
  {                                                                              \
    (void)self, (void)s, (void)type, (void)topic, (void)qos, (void)listener;     \
    last = pool == 0x7007 ? symbol : #id ": wrong pool";                         \
  }

FASTDDS_READER(fastdds2_reader, FASTDDS2_READER)
FASTDDS_READER(fastdds3_reader, FASTDDS3_READER)

STUB void fastdds26_reader(
  uintptr_t self, uintptr_t s, uintptr_t type, uintptr_t topic, uintptr_t qos,
  uintptr_t listener) __asm__(FASTDDS26_READER);
void fastdds26_reader(
  uintptr_t self, uintptr_t s, uintptr_t type, uintptr_t topic, uintptr_t qos, uintptr_t listener)
{
  (void)self, (void)s, (void)type, (void)topic, (void)qos;
  last = listener == 0x5005 ? FASTDDS26_READER : "fastdds26_reader: wrong listener";
}

STUB void fastdds2_history(uintptr_t self, uintptr_t type, uintptr_t topic, uintptr_t qos) __asm__(
  FASTDDS2_HISTORY);
void fastdds2_history(uintptr_t self, uintptr_t type, uintptr_t topic, uintptr_t qos)
{
  (void)self, (void)type, (void)topic, (void)qos;
  last = FASTDDS2_HISTORY;
}

STUB void fastdds3_history(
  uintptr_t self, uintptr_t type, uintptr_t context, uintptr_t topic,
  uintptr_t qos) __asm__(FASTDDS3_HISTORY);
void fastdds3_history(
  uintptr_t self, uintptr_t type, uintptr_t context, uintptr_t topic, uintptr_t qos)
{
  (void)self, (void)type, (void)context, (void)topic;
  last = qos == 4 ? FASTDDS3_HISTORY : "fastdds3_history: wrong qos";
}

STUB uintptr_t fastdds2_update_lost(uintptr_t self, int32_t lost) __asm__(FASTDDS2_UPDATE_LOST);
uintptr_t fastdds2_update_lost(uintptr_t self, int32_t lost)
{
  last = FASTDDS2_UPDATE_LOST;
  return self + (uintptr_t)lost;
}

#define FASTDDS_REMOVE_ONE(id, symbol)                                 \
  STUB uintptr_t id(uintptr_t self, uintptr_t change) __asm__(symbol); \
  uintptr_t id(uintptr_t self, uintptr_t change)                       \
  {                                                                    \
    (void)self, (void)change;                                          \
    last = symbol;                                                     \
    return 1;                                                          \
  }

FASTDDS_REMOVE_ONE(fastdds2_remove_one, FASTDDS2_REMOVE_ONE)
FASTDDS_REMOVE_ONE(fastdds3_remove_one, FASTDDS3_REMOVE_ONE)

// A proxy writer's defragmenter is made inside the call that makes the writer, as in Cyclone 0.10;
// the call goes through the PLT, where orma takes it. The plist's topic name is its fifth word.
STUB void * nn_defrag_new(uintptr_t logcfg, int drop_mode, uint32_t max_samples)
{
  (void)logcfg, (void)max_samples;
  last = "nn_defrag_new";
  return (void *)(uintptr_t)(0xD000 + drop_mode);
}

STUB int ddsi_new_proxy_writer(
  uintptr_t gv, uintptr_t pp, uintptr_t guid, uintptr_t as, const uintptr_t * plist, uintptr_t dq,
  uintptr_t evq, int64_t timestamp, int64_t seq)
{
  (void)gv, (void)pp, (void)guid, (void)as, (void)plist, (void)dq, (void)evq;
  nn_defrag_new(0, timestamp == 7 ? 0 : 1, 4);
  return seq == 9 ? 0 : -1;
}

STUB int32_t ddsi_new_reader(
  uintptr_t rd_out, uintptr_t guid, uintptr_t group, uintptr_t pp, const char * topic,
  uintptr_t type, uintptr_t qos, uintptr_t rhc, uintptr_t status_cb, uintptr_t arg)
{
  (void)rd_out, (void)guid, (void)group, (void)pp, (void)topic, (void)type, (void)qos, (void)rhc;
  (void)status_cb;
  last = "ddsi_new_reader";
  return arg == 0x10 ? 0 : -1;
}

// Every other fragment completes a sample.
STUB void * nn_defrag_rsample(void * defrag, void * rdata, const int64_t * sampleinfo)
{
  (void)defrag;
  last = "nn_defrag_rsample";
  return (*sampleinfo & 1) ? rdata : NULL;
}
