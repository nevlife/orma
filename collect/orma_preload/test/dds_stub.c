// Stands in for libddsc.so and libfastrtps.so / libfastdds.so: the write functions orma times,
// each recording that it was reached and returning what the real one returns on success (Fast DDS
// 2's DataWriter::write true, 3's RETCODE_OK), and Fast DDS 2's reader constructors and loss calls
// (design 20.15). And for librmw_implementation.so's publish and take where the caller links no rmw
// (orma_lttng's test).
#include <stdbool.h>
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

STUB int32_t rmw_publish(const void * publisher, const void * ros_message, void * allocation)
{
  (void)publisher, (void)ros_message, (void)allocation;
  last = "rmw_publish";
  return 0;
}

STUB int32_t rmw_take_with_info(
  const void * subscription, void * ros_message, bool * taken, void * message_info,
  void * allocation)
{
  (void)subscription, (void)ros_message, (void)message_info, (void)allocation;
  *taken = true;
  last = "rmw_take_with_info";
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
#define FASTDDS2_UPDATE_LOST "_ZN8eprosima7fastdds3dds14DataReaderImpl25update_sample_lost_statusEi"
#define FASTDDS2_REMOVE_ONE                                                    \
  "_ZN8eprosima7fastdds3dds6detail17DataReaderHistory17remove_change_subEPNS_" \
  "8fastrtps4rtps13Cache"                                                      \
  "Change_tE"

// The seventh argument of the reader's constructor is on the stack on x86-64.
STUB void fastdds2_reader(
  uintptr_t self, uintptr_t s, uintptr_t type, uintptr_t topic, uintptr_t qos, uintptr_t listener,
  uintptr_t pool) __asm__(FASTDDS2_READER);
void fastdds2_reader(
  uintptr_t self, uintptr_t s, uintptr_t type, uintptr_t topic, uintptr_t qos, uintptr_t listener,
  uintptr_t pool)
{
  (void)self, (void)s, (void)type, (void)topic, (void)qos, (void)listener;
  last = pool == 0x7007 ? FASTDDS2_READER : "fastdds2_reader: wrong pool";
}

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

STUB uintptr_t fastdds2_update_lost(uintptr_t self, int32_t lost) __asm__(FASTDDS2_UPDATE_LOST);
uintptr_t fastdds2_update_lost(uintptr_t self, int32_t lost)
{
  last = FASTDDS2_UPDATE_LOST;
  return self + (uintptr_t)lost;
}

STUB uintptr_t fastdds2_remove_one(uintptr_t self, uintptr_t change) __asm__(FASTDDS2_REMOVE_ONE);
uintptr_t fastdds2_remove_one(uintptr_t self, uintptr_t change)
{
  (void)self, (void)change;
  last = FASTDDS2_REMOVE_ONE;
  return 1;
}
