// The C functions the shim catches still have, in the headers this distro installs, the types it
// was written for: one that changed would be passed on with the wrong arguments (design 20.16.1).
// The ros_trace_* functions need no line here, since intercept_ros.c includes their header, and a
// C++ function's name holds its arguments' types.
#include <rcl/rcl.h>
#include <rmw/rmw.h>

#define SAME(f, ret, ...)                                               \
  _Static_assert(                                                       \
    __builtin_types_compatible_p(__typeof__(&f), ret (*)(__VA_ARGS__)), \
    #f " changed its type: see where orma_preload catches it")

SAME(rcl_wait, rcl_ret_t, rcl_wait_set_t *, int64_t);
SAME(rcl_timer_fini, rcl_ret_t, rcl_timer_t *);
SAME(
  rcl_borrow_loaned_message, rcl_ret_t, const rcl_publisher_t *,
  const rosidl_message_type_support_t *, void **);
SAME(
  rcl_publish_loaned_message, rcl_ret_t, const rcl_publisher_t *, void *,
  rmw_publisher_allocation_t *);
SAME(
  rcl_take_loaned_message, rcl_ret_t, const rcl_subscription_t *, void **, rmw_message_info_t *,
  rmw_subscription_allocation_t *);
SAME(rmw_return_loaned_message_from_publisher, rmw_ret_t, const rmw_publisher_t *, void *);
SAME(rmw_return_loaned_message_from_subscription, rmw_ret_t, const rmw_subscription_t *, void *);
SAME(rmw_publish, rmw_ret_t, const rmw_publisher_t *, const void *, rmw_publisher_allocation_t *);
SAME(
  rmw_take_with_info, rmw_ret_t, const rmw_subscription_t *, void *, bool *, rmw_message_info_t *,
  rmw_subscription_allocation_t *);
SAME(
  rmw_take_loaned_message_with_info, rmw_ret_t, const rmw_subscription_t *, void **, bool *,
  rmw_message_info_t *, rmw_subscription_allocation_t *);
SAME(
  rmw_take_dynamic_message_with_info, rmw_ret_t, const rmw_subscription_t *,
  rosidl_dynamic_typesupport_dynamic_data_t *, bool *, rmw_message_info_t *,
  rmw_subscription_allocation_t *);
SAME(
  rmw_take_serialized_message_with_info, rmw_ret_t, const rmw_subscription_t *,
  rmw_serialized_message_t *, bool *, rmw_message_info_t *, rmw_subscription_allocation_t *);

SAME(rmw_publisher_get_actual_qos, rmw_ret_t, const rmw_publisher_t *, rmw_qos_profile_t *);
SAME(rmw_subscription_get_actual_qos, rmw_ret_t, const rmw_subscription_t *, rmw_qos_profile_t *);

// struct orma_rmw_qos of intercept_rmw.c and the reads of orma_ebpf/src/rmw.rs.
#define AT(type, field, offset) _Static_assert(offsetof(type, field) == (offset), #field)
AT(rmw_qos_profile_t, history, 0);
AT(rmw_qos_profile_t, depth, 8);
AT(rmw_qos_profile_t, reliability, 16);
AT(rmw_qos_profile_t, durability, 20);
AT(rmw_message_info_t, source_timestamp, 0);
AT(rmw_message_info_t, publication_sequence_number, 16);
AT(rmw_message_info_t, publisher_gid.data, 40);
_Static_assert(RMW_MESSAGE_INFO_SEQUENCE_NUMBER_UNSUPPORTED == UINT64_MAX, "unsupported");

#ifdef ORMA_CYCLONE_MAJOR
#include <dds/dds.h>
// Cyclone 0.10's ddsi_endpoint.h uses ddsi_entity.h's types without including it, and
// ddsi_proxy_endpoint.h includes ddsi_entity.h: the order stays out of the include sorting.
// clang-format off
#include <dds/ddsi/ddsi_proxy_endpoint.h>
#include <dds/ddsi/ddsi_endpoint.h>
// clang-format on

SAME(dds_write, dds_return_t, dds_entity_t, const void *);
SAME(dds_write_ts, dds_return_t, dds_entity_t, const void *, dds_time_t);
SAME(dds_writecdr, dds_return_t, dds_entity_t, struct ddsi_serdata *);
SAME(dds_forwardcdr, dds_return_t, dds_entity_t, struct ddsi_serdata *);
#include <dds/ddsi/ddsi_serdata.h>
#include <dds/ddsi/ddsi_sertype.h>

// intercept_loss.c: the serdata ops it wraps, and the received data it reads the number from.
SAME(
  ddsi_sertype_init, void, struct ddsi_sertype *, const char *, const struct ddsi_sertype_ops *,
  const struct ddsi_serdata_ops *, bool);
SAME(
  ddsi_sertype_init_flags, void, struct ddsi_sertype *, const char *,
  const struct ddsi_sertype_ops *, const struct ddsi_serdata_ops *, uint32_t);
AT(struct ddsi_serdata_ops, from_ser, 2 * sizeof(void *));
AT(struct ddsi_serdata_ops, to_ser, 6 * sizeof(void *));
AT(struct ddsi_serdata_ops, to_sample, 9 * sizeof(void *));
AT(struct ddsi_serdata_ops, free, 12 * sizeof(void *));
_Static_assert(sizeof(struct ddsi_serdata_ops) <= 17 * sizeof(void *), "serdata ops");
#if ORMA_CYCLONE_MAJOR < 11
#include <dds/ddsi/ddsi_plist.h>
#include <dds/ddsi/q_protocol.h>
#include <dds/ddsi/q_radmin.h>

AT(struct nn_rdata, rmsg, 0);
AT(struct nn_rdata, submsg_zoff, 24);
_Static_assert(sizeof(struct nn_rmsg) == 48, "the packet follows struct nn_rmsg");
AT(Data_DataFrag_common_t, writerSN, 16);

SAME(
  ddsi_new_proxy_writer, int, struct ddsi_domaingv *, const struct ddsi_guid *,
  const struct ddsi_guid *, struct addrset *, const struct ddsi_plist *, struct nn_dqueue *,
  struct xeventq *, ddsrt_wctime_t, seqno_t);
SAME(
  ddsi_new_reader, dds_return_t, struct ddsi_reader **, struct ddsi_guid *,
  const struct ddsi_guid *, struct ddsi_participant *, const char *, const struct ddsi_sertype *,
  const struct dds_qos *, struct ddsi_rhc *, ddsi_status_cb_t, void *);
SAME(
  nn_defrag_new, struct nn_defrag *, const struct ddsrt_log_cfg *, enum nn_defrag_drop_mode,
  uint32_t);
SAME(
  nn_defrag_rsample, struct nn_rsample *, struct nn_defrag *, struct nn_rdata *,
  const struct nn_rsample_info *);
_Static_assert(offsetof(struct nn_rsample_info, seq) == 0, "nn_rsample_info");
_Static_assert(
  offsetof(ddsi_plist_t, qos) + offsetof(dds_qos_t, topic_name) == 4 * sizeof(uint64_t),
  "the topic name in ddsi_plist_t");
#else
#include <dds/ddsi/ddsi_radmin.h>

SAME(
  ddsi_sertype_init_props, void, struct ddsi_sertype *, const char *,
  const struct ddsi_sertype_ops *, const struct ddsi_serdata_ops *, size_t,
  dds_data_type_properties_t, uint32_t, uint32_t);
AT(struct ddsi_rdata, rmsg, 0);
AT(struct ddsi_rdata, submsg_zoff, 24);
_Static_assert(sizeof(struct ddsi_rmsg) == 48, "the packet follows struct ddsi_rmsg");
SAME(
  ddsi_new_proxy_writer, dds_return_t, struct ddsi_proxy_writer **, struct ddsi_domaingv *,
  const struct ddsi_guid *, const struct ddsi_guid *, struct ddsi_addrset *,
  const struct ddsi_plist *, struct ddsi_dqueue *, struct ddsi_xeventq *, ddsrt_wctime_t,
  ddsi_seqno_t);
#endif
#endif
