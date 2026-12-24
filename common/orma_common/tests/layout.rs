//! The C headers against the Rust types (design 13.5): every field's offset and size, struct
//! sizes, the slot layout functions, and `orma_emit.h` against the catalog.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;

use orma_common::catalog::CATALOG;
use orma_common::events::*;
use orma_common::shm::*;

struct Layout {
    name: &'static str,
    size: usize,
    fields: Vec<(&'static str, usize, usize)>,
}

fn field_size<T, F>(_: fn(&T) -> &F) -> usize {
    size_of::<F>()
}

macro_rules! layout {
    ($t:ident { $($f:ident),* $(,)? }) => {
        Layout {
            name: stringify!($t),
            size: size_of::<$t>(),
            fields: vec![$((
                stringify!($f),
                std::mem::offset_of!($t, $f),
                field_size(|v: &$t| &v.$f),
            )),*],
        }
    };
}

fn layouts() -> Vec<Layout> {
    vec![
        layout!(orma_shm_header {
            magic,
            version,
            header_size,
            thread_size,
            n_threads,
            ring_bytes,
            table_entries,
            backend,
            pid,
            starttime,
            armed,
            options,
            reader_gen,
            pad,
            threads_overflow,
            missing,
            absent,
            reserved,
        }),
        layout!(orma_thread_slot {
            state,
            tid,
            generation,
            depth,
            cur_cb,
            cur_src,
            cur_entry,
            table_overflow,
            depth_overflow,
            reserved0,
            ring_head,
            ring_drops,
            reserved1,
            ring_tail,
            reserved2,
        }),
        layout!(orma_table_entry {
            kind,
            src,
            entry,
            key,
            count,
            sum,
            max,
            hist
        }),
        layout!(orma_record {
            event,
            len,
            flags,
            t_mono_ns
        }),
        layout!(orma_position { pid, tid }),
        layout!(orma_evfile_header {
            magic,
            version,
            pad
        }),
        layout!(orma_ev_rcl_init { context }),
        layout!(orma_ev_rcl_node_init { node, rmw_node }),
        layout!(orma_ev_rmw_endpoint_init {
            rmw_handle,
            gid,
            gid_len,
            pad
        }),
        layout!(orma_ev_rcl_topic_init {
            handle,
            node,
            rmw_handle,
            queue_depth
        }),
        layout!(orma_ev_publish {
            publisher,
            message,
            stamp
        }),
        layout!(orma_ev_rmw_publish {
            rmw_publisher,
            message,
            timestamp,
            stamp
        }),
        layout!(orma_ev_rmw_publish_rcl { message, stamp }),
        layout!(orma_ev_rclcpp_subscription_init {
            subscription_handle,
            subscription
        }),
        layout!(orma_ev_callback_added { handle, callback }),
        layout!(orma_ev_rmw_take {
            rmw_subscription,
            message,
            source_timestamp,
            stamp,
            taken,
            pad
        }),
        layout!(orma_ev_take { message }),
        layout!(orma_ev_rcl_service_init {
            handle,
            node,
            rmw_handle
        }),
        layout!(orma_ev_rcl_timer_init { timer, period }),
        layout!(orma_ev_rclcpp_timer_link_node { timer, node }),
        layout!(orma_ev_rclcpp_callback_register { callback }),
        layout!(orma_ev_callback_start {
            callback,
            is_intra_process,
            pad
        }),
        layout!(orma_ev_handle { handle }),
        layout!(orma_ev_rclcpp_executor_wait_for_work { timeout }),
        layout!(orma_ev_rcl_wait_enter { wait_set, timeout }),
        layout!(orma_ev_rcl_wait_exit { wait_set, ret, pad }),
        layout!(orma_ev_rclcpp_object { object, arg }),
        layout!(orma_ev_rclcpp_callback_owner {
            callback,
            object,
            handle,
            node,
            kind,
            pad,
        }),
        layout!(orma_ev_rcl_executor_claim {
            executor,
            registration,
            entity,
            context,
            group,
            entity_type,
            rclcpp,
        }),
        layout!(orma_ev_rcl_executor_complete {
            executor,
            registration
        }),
        layout!(orma_ev_rcl_ipc_publish {
            publisher,
            message,
            source_timestamp,
            readers
        }),
        layout!(orma_ev_rcl_ipc_take {
            subscription,
            message,
            data,
            source_timestamp,
            stamp,
            local,
            pad,
        }),
        layout!(orma_ev_rcl_loan {
            endpoint,
            message,
            ret,
            subscription
        }),
        layout!(orma_ev_rclpy_take {
            subscription,
            message
        }),
        layout!(orma_ev_rclcpp_ipm_insert_sub_id_for_pub {
            ipm,
            sub_id,
            pub_id,
            use_take_shared_method,
            pad,
        }),
        layout!(orma_ev_callback_code { callback, words }),
        layout!(orma_ev_rmw_topic { rmw_handle }),
        layout!(orma_ev_dds_serialized_size { size }),
        layout!(orma_ev_flux_channel_init {
            channel,
            dev,
            ino,
            publisher,
            slot_count,
            slot_size,
            stamp_offset,
        }),
        layout!(orma_ev_flux_claim {
            channel,
            slot,
            result,
            loan,
            pad
        }),
        layout!(orma_ev_flux_loan { channel, slot, pad }),
        layout!(orma_ev_flux_loan_end {
            channel,
            slot,
            result
        }),
        layout!(orma_ev_flux_commit {
            channel,
            ticket,
            nbytes,
            stamp,
            slot,
            woke
        }),
        layout!(orma_ev_flux_take {
            channel,
            ticket,
            lost,
            stamp,
            slot,
            pad
        }),
        layout!(orma_ev_flux_release {
            channel,
            ticket,
            held,
            pad
        }),
        layout!(orma_ev_flux_refused {
            channel,
            reason,
            pad
        }),
        layout!(orma_ev_flux_wait {
            executor,
            timeout_ns,
            sources,
            pad
        }),
        layout!(orma_ev_flux_wake {
            executor,
            result,
            entry
        }),
        layout!(orma_ev_flux_callback_start {
            executor,
            endpoint,
            entry,
            pad
        }),
        layout!(orma_ev_flux_callback_end {
            executor,
            channel,
            entry,
            delivered
        }),
        layout!(orma_ev_flux_endpoint_init {
            endpoint,
            fingerprint,
            role,
            lang
        }),
        layout!(orma_ev_flux_py_gil { phase, pad }),
        layout!(orma_ev_flux_py_ready { channel, ticket }),
        layout!(orma_ev_flux_record_drop {
            channel,
            ticket,
            count,
            reason
        }),
        layout!(orma_ev_flux_gpu_wedged { result, pad }),
        layout!(orma_ev_flux_held_drop {
            channel,
            slot,
            reason
        }),
        layout!(orma_ev_flux_callback_input { channel, ticket }),
        layout!(orma_ev_sched_switch {
            prev_state,
            next_tid,
            cpu
        }),
        layout!(orma_ev_sched_wakeup { tid, target_cpu }),
        layout!(orma_ev_dds_write {
            writer,
            duration_ns
        }),
        layout!(orma_ev_rmw_call {
            handle,
            duration_ns,
            op,
            ret,
            taken,
            pad
        }),
        layout!(orma_ev_dds_reader { object, kind, pad }),
        layout!(orma_ev_dds_loss {
            object,
            kind,
            count
        }),
        layout!(orma_ev_dds_endpoint { object, kind, pad }),
        layout!(orma_ev_dds_sample { object, seq }),
        layout!(orma_ev_rmw_publish_ret {
            rmw_publisher,
            message,
            stamp,
            real_ns,
            duration_ns,
            ret,
            pad
        }),
        layout!(orma_ev_rmw_take_seq {
            rmw_subscription,
            seq,
            publisher_0,
            publisher_1
        }),
        layout!(orma_ev_rmw_qos {
            rmw_handle,
            depth,
            history,
            reliability,
            durability,
            pad
        }),
        layout!(orma_ev_cuda_call {
            duration_ns,
            bytes,
            api,
            result,
            dst,
            src,
            sides,
            pad
        }),
        layout!(orma_ev_span { key }),
        layout!(orma_ev_futex_wait {
            uaddr,
            duration_ns,
            op,
            ret
        }),
    ]
}

fn include_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../collect/orma_preload/include")
}

/// Fields that tile the struct leave no padding, which `Plain` needs, and none unlisted.
#[test]
fn fields_tile_every_struct() {
    for l in layouts() {
        let mut at = 0;
        for (name, offset, size) in &l.fields {
            assert_eq!(*offset, at, "{}.{name} after a gap", l.name);
            at += size;
        }
        assert_eq!(at, l.size, "{} ends past its last field", l.name);
    }
}

#[test]
fn every_payload_type_is_laid_out() {
    let laid: BTreeSet<_> = layouts().iter().map(|l| l.name).collect();
    for e in CATALOG.iter().filter(|e| e.payload != "()") {
        assert!(
            laid.contains(e.payload),
            "{} ({}) has no layout check",
            e.payload,
            e.name
        );
    }
}

#[test]
fn c_agrees_with_rust() {
    let mut c = String::from("#include <stdio.h>\n#include <stddef.h>\n");
    for _ in 0..2 {
        for h in ["orma_shm.h", "orma_events.h", "orma_emit.h"] {
            c += &format!("#include \"orma_preload/{h}\"\n");
        }
    }
    for l in layouts() {
        let t = l.name;
        c += &format!(
            "_Static_assert(sizeof({t}) == {}, \"sizeof {t}\");\n",
            l.size
        );
        for (f, offset, size) in &l.fields {
            c += &format!(
                "_Static_assert(offsetof({t}, {f}) == {offset} && sizeof((({t} *)0)->{f}) == \
                 {size}, \"{t}.{f}\");\n"
            );
        }
    }
    let cases = [
        (1u32, 64u32),
        (3, 4096),
        (ORMA_TABLE_ENTRIES_DEFAULT, ORMA_RING_BYTES_DEFAULT),
    ];
    c += "int main(void)\n{\n";
    for (entries, ring) in cases {
        c += &format!(
            "  printf(\"%zu %zu\\n\", orma_ring_offset({entries}), orma_thread_size({entries}, \
             {ring}));\n"
        );
    }
    c += "  return 0;\n}\n";
    let dir = std::env::temp_dir().join(format!("orma_layout_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (src, exe) = (dir.join("layout.c"), dir.join("layout"));
    std::fs::write(&src, c).unwrap();
    let built = Command::new("cc")
        .args(["-std=c17", "-Wall", "-Wextra", "-Werror", "-pedantic", "-I"])
        .arg(include_dir())
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .status()
        .unwrap();
    assert!(built.success(), "{} failed to build", src.display());
    let out = Command::new(&exe).output().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let want: String = cases
        .iter()
        .map(|&(e, r)| format!("{} {}\n", orma_ring_offset(e), orma_thread_size(e, r)))
        .collect();
    assert_eq!(String::from_utf8(out.stdout).unwrap(), want);
}

/// `orma_emit_<name>(const <payload> * ev, const char * ...)` for exactly the emitted events.
#[test]
fn emit_header_matches_the_catalog() {
    let text = std::fs::read_to_string(include_dir().join("orma_preload/orma_emit.h")).unwrap();
    let mut declared = BTreeSet::new();
    for decl in text
        .split(';')
        .filter_map(|d| d.split_once("void orma_emit_"))
    {
        let (name, args) = decl.1.split_once('(').unwrap();
        let args = args.trim_end_matches(')');
        let e = CATALOG.iter().find(|e| e.name == name);
        let e = e.unwrap_or_else(|| panic!("orma_emit_{name} has no event"));
        let first = args.split(',').next().unwrap().trim();
        let want = if e.payload == "()" {
            "void".to_string()
        } else {
            format!("const {} * ev", e.payload)
        };
        assert_eq!(first, want, "orma_emit_{name}'s payload");
        assert_eq!(
            args.matches("const char *").count(),
            e.strings as usize,
            "orma_emit_{name}"
        );
        declared.insert(name.trim().to_string());
    }
    let emitted: BTreeSet<_> = CATALOG
        .iter()
        .filter(|e| e.emitted)
        .map(|e| e.name.to_string())
        .collect();
    assert_eq!(declared, emitted);
}

#[test]
fn catalog_holds_every_event_once() {
    let header = include_dir().join("orma_preload/orma_events.h");
    let text = std::fs::read_to_string(header).unwrap();
    let mut defined = BTreeSet::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("#define ORMA_EV_") {
            let (name, value) = rest.split_once(' ').unwrap();
            if name != "LIMIT" {
                defined.insert(value.parse::<u16>().unwrap());
            }
        }
    }
    let ids: Vec<_> = CATALOG.iter().map(|e| e.id).collect();
    let unique: BTreeSet<_> = ids.iter().copied().collect();
    assert_eq!(unique.len(), ids.len(), "an event number twice");
    assert!(ids.iter().all(|id| *id < ORMA_EV_LIMIT));
    defined.remove(&ORMA_EV_PAD);
    assert_eq!(defined, unique);
}
