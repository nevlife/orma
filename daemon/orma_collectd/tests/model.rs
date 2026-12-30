//! The model against synthetic event streams: exact counts, pairing, flows,
//! the rcl publish ABI, per-node CPU, and `orma analyze` on a recording built the same way.

use std::path::PathBuf;

use orma_collectd::analyze::View;
use orma_collectd::model::symbols::{Resolver, shorten};
use orma_collectd::model::{Model, Sample, procfs};
use orma_collectd::sources::ormad::Sel;
use orma_common::Plain;
use orma_common::events::*;
use orma_common::shm::{ORMA_AGG_CALLBACK, ORMA_AGG_OFFCPU, ORMA_AGG_WAIT, ORMA_SRC_ROS};
use orma_proto::Ingest;
use orma_proto::msg::*;
use orma_proto::records;

const W: u64 = 1_000_000_000;
const MS: u64 = 1_000_000;
const US: u64 = 1_000;
const MIB: u64 = 1 << 20;
const T0: u64 = 100 * W;
/// Init events come just before the data.
const INIT: u64 = T0 - MS;
/// `CLOCK_REALTIME - CLOCK_MONOTONIC` of the synthetic host.
const REAL: u64 = 1_790_000_000 * W;

fn stamp_of(real_ns: u64) -> u64 {
    (real_ns / W) | ((real_ns % W) << 32)
}

/// A wall-clock `header.stamp` taken at monotonic time `t`.
fn wall(t: u64) -> u64 {
    stamp_of(t + REAL)
}

struct H {
    m: Model,
    batch: Vec<u8>,
    method: Method,
    windows: Vec<Window>,
}

impl H {
    fn offline() -> Self {
        H {
            m: Model::offline(),
            batch: Vec::new(),
            method: Method::Preload,
            windows: Vec::new(),
        }
    }

    fn ev<T: Plain>(&mut self, pid: u32, tid: u32, t: u64, event: u16, p: T, s: &[&[u8]]) {
        records::encode_positioned(&mut self.batch, pid, tid, event, t, &p, s);
    }

    /// Hands the records so far to the model by `self.method`.
    fn feed(&mut self) {
        let batch = std::mem::take(&mut self.batch);
        for r in records::positioned(&batch) {
            self.m.record(self.method, &r.unwrap());
        }
    }

    fn window(&mut self, end: u64) -> Window {
        self.feed();
        let w = self.m.window(end, end + REAL, W, false);
        self.windows.push(w.clone());
        w
    }

    fn node(&mut self, pid: u32, node: u64, name: &str, ns: &str) {
        let p = orma_ev_rcl_node_init { node, rmw_node: 0 };
        self.ev(
            pid,
            pid,
            INIT + 1,
            ORMA_EV_RCL_NODE_INIT,
            p,
            &[name.as_bytes(), ns.as_bytes()],
        );
    }

    fn publisher(&mut self, pid: u32, handle: u64, node: u64, rmw: u64, topic: &str) {
        let p = orma_ev_rcl_topic_init {
            handle,
            node,
            rmw_handle: rmw,
            queue_depth: 10,
        };
        self.ev(
            pid,
            pid,
            INIT + 2,
            ORMA_EV_RCL_PUBLISHER_INIT,
            p,
            &[topic.as_bytes()],
        );
    }

    /// rcl handle `h`, rmw handle `h + 1`, rclcpp object `h + 2`, callback `h + 3`.
    fn subscription(&mut self, pid: u32, h: u64, node: u64, topic: &str) {
        let p = orma_ev_rcl_topic_init {
            handle: h,
            node,
            rmw_handle: h + 1,
            queue_depth: 10,
        };
        self.ev(
            pid,
            pid,
            INIT + 2,
            ORMA_EV_RCL_SUBSCRIPTION_INIT,
            p,
            &[topic.as_bytes()],
        );
        let p = orma_ev_rclcpp_subscription_init {
            subscription_handle: h,
            subscription: h + 2,
        };
        self.ev(pid, pid, INIT + 3, ORMA_EV_RCLCPP_SUBSCRIPTION_INIT, p, &[]);
        let p = orma_ev_callback_added {
            handle: h + 2,
            callback: h + 3,
        };
        self.ev(
            pid,
            pid,
            INIT + 4,
            ORMA_EV_RCLCPP_SUBSCRIPTION_CALLBACK_ADDED,
            p,
            &[],
        );
    }

    fn timer(&mut self, pid: u32, timer: u64, period: i64, node: u64, callback: u64) {
        self.ev(
            pid,
            pid,
            INIT + 2,
            ORMA_EV_RCL_TIMER_INIT,
            orma_ev_rcl_timer_init { timer, period },
            &[],
        );
        let p = orma_ev_callback_added {
            handle: timer,
            callback,
        };
        self.ev(
            pid,
            pid,
            INIT + 3,
            ORMA_EV_RCLCPP_TIMER_CALLBACK_ADDED,
            p,
            &[],
        );
        let p = orma_ev_rclcpp_timer_link_node { timer, node };
        self.ev(pid, pid, INIT + 4, ORMA_EV_RCLCPP_TIMER_LINK_NODE, p, &[]);
    }

    /// `rcl_publish`, then 1 ns later on the same thread a publish call that took no time and
    /// stamped the message `ts`.
    #[allow(clippy::too_many_arguments)]
    fn publish(&mut self, pid: u32, tid: u32, t: u64, rcl: u64, rmw: u64, ts: i64, stamp: u64) {
        let p = orma_ev_publish {
            publisher: rcl,
            message: 1,
            stamp,
        };
        self.ev(pid, tid, t - 1, ORMA_EV_RCL_PUBLISH, p, &[]);
        self.publish_ret(pid, tid, t, rmw, (ts, ts), stamp);
    }

    /// The return at `t` of a publish call whose source timestamp lies in `real`.
    fn publish_ret(&mut self, pid: u32, tid: u32, t: u64, rmw: u64, real: (i64, i64), stamp: u64) {
        let p = orma_ev_rmw_publish_ret {
            rmw_publisher: rmw,
            message: 1,
            stamp,
            real_ns: real.1,
            duration_ns: (real.1 - real.0) as u64,
            ret: 0,
            pad: 0,
        };
        self.ev(pid, tid, t, ORMA_EV_RMW_PUBLISH_RET, p, &[]);
    }

    fn take(&mut self, pid: u32, tid: u32, t: u64, rmw: u64, ts: i64, stamp: u64) {
        let p = orma_ev_rmw_take {
            rmw_subscription: rmw,
            message: 1,
            source_timestamp: ts,
            stamp,
            taken: 1,
            pad: 0,
        };
        self.ev(pid, tid, t, ORMA_EV_RMW_TAKE, p, &[]);
    }

    fn cb(&mut self, pid: u32, tid: u32, t0: u64, t1: u64, callback: u64) {
        let p = orma_ev_callback_start {
            callback,
            is_intra_process: 0,
            pad: 0,
        };
        self.ev(pid, tid, t0, ORMA_EV_CALLBACK_START, p, &[]);
        self.ev(
            pid,
            tid,
            t1,
            ORMA_EV_CALLBACK_END,
            orma_ev_handle { handle: callback },
            &[],
        );
    }

    fn start(&mut self, pid: u32, tid: u32, t: u64, callback: u64, intra: bool) {
        let p = orma_ev_callback_start {
            callback,
            is_intra_process: u32::from(intra),
            pad: 0,
        };
        self.ev(pid, tid, t, ORMA_EV_CALLBACK_START, p, &[]);
    }

    fn end(&mut self, pid: u32, tid: u32, t: u64, callback: u64) {
        self.ev(
            pid,
            tid,
            t,
            ORMA_EV_CALLBACK_END,
            orma_ev_handle { handle: callback },
            &[],
        );
    }

    fn wait(&mut self, pid: u32, tid: u32, t0: u64, t1: u64, wait_set: u64) {
        let p = orma_ev_rcl_wait_enter {
            wait_set,
            timeout: -1,
        };
        self.ev(pid, tid, t0, ORMA_EV_RCL_WAIT_ENTER, p, &[]);
        let p = orma_ev_rcl_wait_exit {
            wait_set,
            ret: 0,
            pad: 0,
        };
        self.ev(pid, tid, t1, ORMA_EV_RCL_WAIT_EXIT, p, &[]);
    }

    #[allow(clippy::too_many_arguments)]
    fn cuda(&mut self, pid: u32, tid: u32, t: u64, api: u32, dur: u64, bytes: u64, result: i32) {
        let p = orma_ev_cuda_call {
            duration_ns: dur,
            bytes,
            api,
            result,
            ..Default::default()
        };
        self.ev(pid, tid, t, ORMA_EV_CUDA_CALL, p, &[]);
    }

    /// A memory call or copy of `bytes` at `dst` (and from `src`), its sides in `sides`.
    #[allow(clippy::too_many_arguments)]
    fn cuda_mem(
        &mut self,
        pid: u32,
        t: u64,
        api: u32,
        dur: u64,
        bytes: u64,
        at: (u64, u64),
        sides: u32,
    ) {
        let p = orma_ev_cuda_call {
            duration_ns: dur,
            bytes,
            api,
            dst: at.0,
            src: at.1,
            sides,
            ..Default::default()
        };
        self.ev(pid, pid, t, ORMA_EV_CUDA_CALL, p, &[]);
    }

    fn dds_write(&mut self, pid: u32, tid: u32, t: u64, dur: u64) {
        let p = orma_ev_dds_write {
            writer: 0x77,
            duration_ns: dur,
        };
        self.ev(pid, tid, t, ORMA_EV_DDS_WRITE, p, &[]);
    }

    #[allow(clippy::too_many_arguments)]
    fn rmw_call(&mut self, pid: u32, t: u64, handle: u64, dur: u64, op: u32, taken: bool) {
        let p = orma_ev_rmw_call {
            handle,
            duration_ns: dur,
            op,
            taken: u32::from(taken),
            ..Default::default()
        };
        self.ev(pid, pid, t, ORMA_EV_RMW_CALL, p, &[]);
    }

    fn futex(&mut self, pid: u32, tid: u32, t: u64, dur: u64) {
        let p = orma_ev_futex_wait {
            uaddr: 0x1000,
            duration_ns: dur,
            op: 0,
            ret: 0,
        };
        self.ev(pid, tid, t, ORMA_EV_FUTEX_WAIT, p, &[]);
    }

    fn span(&mut self, pid: u32, tid: u32, t: u64, key: u64, name: &str) {
        let p = orma_ev_span { key };
        self.ev(pid, tid, t, ORMA_EV_SPAN_BEGIN, p, &[name.as_bytes()]);
    }

    fn span_end(&mut self, pid: u32, tid: u32, t: u64, key: u64) {
        self.ev(pid, tid, t, ORMA_EV_SPAN_END, orma_ev_span { key }, &[]);
    }

    fn switch(&mut self, prev_pid: u32, prev: u32, t: u64, next: u32) {
        let p = orma_ev_sched_switch {
            prev_state: 0,
            next_tid: next,
            cpu: 3,
        };
        self.ev(prev_pid, prev, t, ORMA_EV_SCHED_SWITCH, p, &[]);
    }
}

fn topic<'a>(w: &'a Window, id: &str) -> &'a Topic {
    w.topics
        .iter()
        .find(|t| t.id == id)
        .unwrap_or_else(|| panic!("no topic {id}"))
}

fn sub<'a>(w: &'a Window, topic: &str, node_pid: u32) -> &'a Subscription {
    w.subscriptions
        .iter()
        .find(|s| s.topic == topic && s.node.starts_with(&format!("n:{node_pid}:")))
        .unwrap_or_else(|| panic!("no subscription of {node_pid} on {topic}"))
}

fn flows(w: &Window, kind: FlowKind) -> Vec<&Flow> {
    w.flows.iter().filter(|f| f.kind == kind).collect()
}

fn cb(w: &Window, pid: u32, handle: u64) -> &Callback {
    let id = format!("c:{pid}:0:ros:{handle:x}");
    w.callbacks
        .iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("no {id}"))
}

const CHATTER: &str = "topic:ros:/chatter";

/// One talker, three listeners in three processes: every take pairs with its publish, every
/// interval is exact.
fn fan_out(h: &mut H, n: u64) {
    const LISTENERS: [u32; 3] = [200, 300, 400];
    h.node(100, 0xa0, "talker", "/");
    h.publisher(100, 0xb0, 0xa0, 0xb1, "/chatter");
    for pid in LISTENERS {
        h.node(pid, 0xc0, "listener", "/");
        h.subscription(pid, 0xd0, 0xc0, "/chatter");
    }
    for i in 0..n {
        let t = T0 + i * 10 * MS;
        h.publish(100, 100, t, 0xb0, 0xb1, 1000 + i as i64, wall(t));
        for (k, pid) in LISTENERS.into_iter().enumerate() {
            let hop = 30 * US + k as u64 * 10 * US;
            h.wait(pid, pid, t - MS, t + hop - 5 * US, 0xee);
            h.take(pid, pid, t + hop, 0xd1, 1000 + i as i64, wall(t));
            h.cb(pid, pid, t + hop + 2 * US, t + hop + 102 * US, 0xd3);
        }
    }
}

#[test]
fn fan_out_counts_and_intervals_are_exact() {
    let mut h = H::offline();
    fan_out(&mut h, 50);
    let w = h.window(T0 + W);
    let t = topic(&w, CHATTER);
    assert_eq!(t.pub_hz, Some(50.0));
    assert_eq!(t.hop.as_ref().unwrap().n, 150);
    assert_eq!(t.drops.ambiguous, Some(0));
    assert_eq!(t.age_pub.as_ref().unwrap().max_ns, 0);
    for (k, pid) in [200u32, 300, 400].into_iter().enumerate() {
        let hop = 30 * US + k as u64 * 10 * US;
        let s = sub(&w, CHATTER, pid);
        assert_eq!(s.recv_hz, Some(50.0));
        let lat = s.hop.as_ref().unwrap();
        assert_eq!((lat.n, lat.mean_ns, lat.max_ns), (50, hop, hop));
        let wake = s.wake.as_ref().unwrap();
        assert_eq!((wake.n, wake.max_ns), (50, hop - 5 * US));
        assert_eq!((s.lost, s.lost_by), (Some(0), Some(LostBy::Pairing)));
        let c = cb(&w, pid, 0xd3);
        assert_eq!(c.hz, Some(50.0));
        assert_eq!(c.kind, CallbackKind::Sub);
        assert_eq!(c.topic.as_deref(), Some(CHATTER));
        assert_eq!(c.duration.as_ref().unwrap().max_ns, 100 * US);
        assert_eq!(c.dispatch.as_ref().unwrap().max_ns, 7 * US);
        assert_eq!(c.age.as_ref().unwrap().max_ns, hop + 2 * US);
        let e = w
            .executors
            .iter()
            .find(|e| e.id.starts_with(&format!("e:{pid}:")))
            .unwrap();
        assert_eq!(e.wait.as_ref().unwrap().n, 50);
        assert_eq!(e.callbacks, vec![c.id.clone()]);
    }
    let mut samples = h.m.take_samples();
    for _ in 0..3 {
        h.window(h.windows.last().unwrap().t_mono_ns + W);
        samples.extend(h.m.take_samples());
    }
    let deliveries: Vec<_> = samples
        .iter()
        .filter_map(|s| match s {
            Sample::Delivery(d) => Some(d),
            _ => None,
        })
        .collect();
    assert_eq!(deliveries.len(), 150);
    assert!(deliveries.iter().all(|d| d.callback_ns == Some(100 * US)
        && d.dispatch_ns.is_some()
        && d.pub_pid == Some(100)));
}

/// rclcpp with intra-process on: `SubscriptionIntraProcess` copies the callback and announces the
/// copy before the subscription announces its own (design 20.16.9). Messages over rmw start the
/// subscription's callback, intra-process ones the copy. One row, both counted.
#[test]
fn an_intra_process_subscription_is_one_callback_row() {
    let mut h = H::offline();
    h.node(100, 0xa0, "talker", "/");
    h.publisher(100, 0xb0, 0xa0, 0xb1, "/chatter");
    h.node(200, 0xc0, "listener", "/");
    let p = orma_ev_callback_added {
        handle: 0xe2,
        callback: 0xe3,
    };
    h.ev(
        200,
        200,
        INIT + 1,
        ORMA_EV_RCLCPP_SUBSCRIPTION_CALLBACK_ADDED,
        p,
        &[],
    );
    let p = orma_ev_rclcpp_subscription_init {
        subscription_handle: 0xd0,
        subscription: 0xe2,
    };
    h.ev(200, 200, INIT + 2, ORMA_EV_RCLCPP_SUBSCRIPTION_INIT, p, &[]);
    h.subscription(200, 0xd0, 0xc0, "/chatter");
    for i in 0..50 {
        let t = T0 + i * 10 * MS;
        h.publish(100, 100, t, 0xb0, 0xb1, 1000 + i as i64, wall(t));
        h.wait(200, 200, t - MS, t + 25 * US, 0xee);
        h.take(200, 200, t + 30 * US, 0xd1, 1000 + i as i64, wall(t));
        h.cb(200, 200, t + 32 * US, t + 132 * US, 0xd3);
        h.start(200, 200, t + 5 * MS, 0xe3, true);
        h.end(200, 200, t + 5 * MS + 100 * US, 0xe3);
    }
    let w = h.window(T0 + W);
    let rows: Vec<&Callback> = w
        .callbacks
        .iter()
        .filter(|c| c.id.starts_with("c:200:"))
        .collect();
    assert_eq!(
        rows.len(),
        1,
        "{:?}",
        rows.iter().map(|c| &c.id).collect::<Vec<_>>()
    );
    let c = rows[0];
    assert_eq!(c.kind, CallbackKind::Sub);
    assert_eq!(c.topic.as_deref(), Some(CHATTER));
    assert_eq!(c.hz, Some(100.0));
    assert_eq!(c.intra_pct, Some(50.0));
}

#[test]
fn same_timestamp_on_two_topics_pairs_each_with_its_own() {
    let mut h = H::offline();
    h.node(100, 0xa0, "a", "/");
    h.publisher(100, 0x10, 0xa0, 0x11, "/a");
    h.node(101, 0xa0, "b", "/");
    h.publisher(101, 0x20, 0xa0, 0x21, "/b");
    h.node(200, 0xc0, "sa", "/");
    h.subscription(200, 0x30, 0xc0, "/a");
    h.node(201, 0xc0, "sb", "/");
    h.subscription(201, 0x40, 0xc0, "/b");
    h.publish(100, 100, T0 + MS, 0x10, 0x11, 777, 0);
    h.publish(101, 101, T0 + 2 * MS, 0x20, 0x21, 777, 0);
    h.take(200, 200, T0 + 3 * MS, 0x31, 777, 0);
    h.take(201, 201, T0 + 4 * MS, 0x41, 777, 0);
    let w = h.window(T0 + W);
    let a = topic(&w, "topic:ros:/a");
    let b = topic(&w, "topic:ros:/b");
    assert_eq!(a.hop.as_ref().unwrap().max_ns, 2 * MS);
    assert_eq!(b.hop.as_ref().unwrap().max_ns, 2 * MS);
    assert_eq!((a.drops.ambiguous, b.drops.ambiguous), (Some(0), Some(0)));
}

#[test]
fn same_timestamp_from_two_publishers_of_one_topic_is_ambiguous() {
    let mut h = H::offline();
    for pid in [100u32, 102] {
        h.node(pid, 0xa0, "p", "/");
        h.publisher(pid, 0x10, 0xa0, 0x11, "/c");
    }
    h.node(200, 0xc0, "s", "/");
    h.subscription(200, 0x30, 0xc0, "/c");
    h.publish(100, 100, T0 + MS, 0x10, 0x11, 999, 0);
    h.publish(102, 102, T0 + 2 * MS, 0x10, 0x11, 999, 0);
    h.take(200, 200, T0 + 3 * MS, 0x31, 999, 0);
    h.publish(100, 100, T0 + 4 * MS, 0x10, 0x11, 1000, 0);
    h.take(200, 200, T0 + 5 * MS, 0x31, 1000, 0);
    let w = h.window(T0 + W);
    let c = topic(&w, "topic:ros:/c");
    assert_eq!(c.drops.ambiguous, Some(1));
    assert_eq!(c.hop.as_ref().unwrap().n, 1);
    assert_eq!(sub(&w, "topic:ros:/c", 200).recv_hz, Some(2.0));
}

#[test]
fn a_take_that_arrives_before_its_publish_still_pairs() {
    let mut h = H::offline();
    h.node(100, 0xa0, "p", "/");
    h.publisher(100, 0x10, 0xa0, 0x11, "/late");
    h.node(200, 0xc0, "s", "/");
    h.subscription(200, 0x30, 0xc0, "/late");
    h.take(200, 200, T0 + W - MS, 0x31, 5, 0);
    let w = h.window(T0 + W);
    assert!(topic(&w, "topic:ros:/late").hop.is_none());
    h.publish(100, 100, T0 + W - 3 * MS, 0x10, 0x11, 5, 0);
    let w = h.window(T0 + 2 * W);
    assert_eq!(
        topic(&w, "topic:ros:/late").hop.as_ref().unwrap().max_ns,
        2 * MS
    );
}

#[test]
fn loss_is_counted_only_on_connected_subscriptions() {
    let mut h = H::offline();
    h.node(100, 0xa0, "p", "/");
    h.publisher(100, 0x10, 0xa0, 0x11, "/l");
    h.node(200, 0xc0, "s", "/");
    h.subscription(200, 0x30, 0xc0, "/l");
    h.node(300, 0xc0, "never", "/");
    h.subscription(300, 0x30, 0xc0, "/l");
    for i in 0..10u64 {
        let t = T0 + i * 10 * MS;
        h.publish(100, 100, t, 0x10, 0x11, 1 + i as i64, 0);
        if i != 3 && i != 7 {
            h.take(200, 200, t + 50 * US, 0x31, 1 + i as i64, 0);
        }
    }
    let mut lost = 0;
    for k in 1..=7 {
        let w = h.window(T0 + k * W);
        lost += sub(&w, "topic:ros:/l", 200).lost.unwrap();
        assert_eq!(sub(&w, "topic:ros:/l", 300).lost, None);
    }
    assert_eq!(lost, 2);
}

/// Node /fuse (0xe1) takes /in1 and /in2 and publishes /out from a timer; node /other (0xe2) in
/// the same process publishes /out2.
fn fuse(h: &mut H) {
    h.node(500, 0xe1, "fuse", "/");
    h.node(500, 0xe2, "other", "/");
    h.subscription(500, 0x10, 0xe1, "/in1");
    h.subscription(500, 0x20, 0xe1, "/in2");
    h.publisher(500, 0x30, 0xe1, 0x31, "/out");
    h.publisher(500, 0x40, 0xe2, 0x41, "/out2");
    h.timer(500, 0x50, 100 * MS as i64, 0xe1, 0x51);
}

#[test]
fn stamp_flows_link_exact_stamps_in_one_node_and_abstain_otherwise() {
    let mut h = H::offline();
    fuse(&mut h);
    let s1 = wall(T0);
    let s2 = wall(T0 + MS);
    h.take(500, 501, T0 + 10 * MS, 0x11, 0, s1);
    h.cb(500, 501, T0 + 10 * MS + US, T0 + 11 * MS, 0x13);
    h.start(500, 502, T0 + 30 * MS, 0x51, false);
    h.publish(500, 502, T0 + 30 * MS + US, 0x30, 0x31, 0, s1);
    h.end(500, 502, T0 + 31 * MS, 0x51);
    h.take(500, 501, T0 + 40 * MS, 0x11, 0, s2);
    h.take(500, 501, T0 + 41 * MS, 0x21, 0, s2);
    h.publish(500, 502, T0 + 50 * MS, 0x30, 0x31, 0, s2);
    h.publish(500, 502, T0 + 60 * MS, 0x30, 0x31, 0, wall(T0 + 59 * MS));
    h.publish(500, 503, T0 + 70 * MS, 0x40, 0x41, 0, s1);
    let w = h.window(T0 + W);
    let stamp = flows(&w, FlowKind::Stamp);
    let linked: Vec<_> = stamp.iter().filter(|f| f.count > 0).collect();
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0].input, "topic:ros:/in1");
    assert_eq!(linked[0].output, "topic:ros:/out");
    assert_eq!(linked[0].count, 1);
    assert_eq!(linked[0].dwell.as_ref().unwrap().max_ns, 20 * MS + US);
    assert_eq!(linked[0].ambiguous, 1);
    let in2 = stamp.iter().find(|f| f.input == "topic:ros:/in2").unwrap();
    assert_eq!((in2.count, in2.ambiguous), (0, 1));
    let blind = flows(&w, FlowKind::Blind);
    assert_eq!(blind.len(), 1);
    assert_eq!(
        (blind[0].output.as_str(), blind[0].count),
        ("topic:ros:/out", 1)
    );
    assert!(w.flows.iter().all(|f| f.output != "topic:ros:/out2"));
    assert_eq!(topic(&w, "topic:ros:/out").expected_hz, Some(10.0));
}

/// roscope `stamp-false-edge`: the first 8 bytes of a message without a header can look like a
/// time; such values fail the clock check and never link two topics.
#[test]
fn bytes_that_only_look_like_a_stamp_do_not_link() {
    let mut h = H::offline();
    fuse(&mut h);
    let fake = stamp_of(42 * W + 7);
    for i in 0..20u64 {
        h.take(500, 501, T0 + i * MS, 0x11, 0, fake + (i << 32));
        h.publish(
            500,
            502,
            T0 + i * MS + 500 * US,
            0x30,
            0x31,
            0,
            fake + (i << 32),
        );
    }
    let w = h.window(T0 + W);
    assert!(w.flows.is_empty(), "{:?}", w.flows);
    assert!(topic(&w, "topic:ros:/in1").age_take.is_none());
}

#[test]
fn sim_time_stamps_link_once_clock_is_published() {
    let mut h = H::offline();
    fuse(&mut h);
    h.node(600, 0xa0, "sim", "/");
    h.publisher(600, 0x60, 0xa0, 0x61, "/clock");
    let sim = stamp_of(42 * W);
    h.publish(600, 600, T0, 0x60, 0x61, 0, stamp_of(42 * W + 5 * MS));
    h.take(500, 501, T0 + MS, 0x11, 0, sim);
    h.publish(500, 502, T0 + 2 * MS, 0x30, 0x31, 0, sim);
    let w = h.window(T0 + W);
    let f = flows(&w, FlowKind::Stamp);
    assert_eq!((f.len(), f[0].count), (1, 1));
    assert_eq!(
        topic(&w, "topic:ros:/in1")
            .age_take
            .as_ref()
            .unwrap()
            .max_ns,
        5 * MS
    );
}

#[test]
fn a_bag_ages_against_its_clock_and_wall_time_returns_when_the_clock_stops() {
    let mut h = H::offline();
    fuse(&mut h);
    h.node(600, 0xa0, "player", "/");
    h.publisher(600, 0x60, 0xa0, 0x61, "/clock");
    // Recorded 16 days before the synthetic host's wall time.
    let recorded = |t: u64| stamp_of(t + REAL - 16 * 86_400 * W);
    h.publish(600, 600, T0, 0x60, 0x61, 0, recorded(T0 + 5 * MS));
    h.take(500, 501, T0 + MS, 0x11, 0, recorded(T0));
    h.publish(500, 502, T0 + 2 * MS, 0x30, 0x31, 0, recorded(T0));
    let w = h.window(T0 + W);
    let f = flows(&w, FlowKind::Stamp);
    assert_eq!((f.len(), f[0].count), (1, 1));
    let age = |w: &Window| {
        topic(w, "topic:ros:/in1")
            .age_take
            .as_ref()
            .map(|a| a.max_ns)
    };
    assert_eq!(age(&w), Some(5 * MS));
    // Three seconds after the last /clock, a wall-clock stamp ages against wall time again.
    let t = T0 + 3 * W;
    h.take(500, 501, t, 0x11, 0, wall(t - 7 * MS));
    let w = h.window(t + W);
    assert_eq!(age(&w), Some(7 * MS));
}

#[test]
fn copies_are_told_apart_by_the_memory_their_process_made() {
    const DH: u32 = ORMA_CUDA_DEVICE | ORMA_CUDA_HOST << 4;
    const DD: u32 = ORMA_CUDA_DEVICE | ORMA_CUDA_DEVICE << 4;
    let (reg, dev, host) = (0x10_0000, 0x7000_0000, 0x40_0000);
    let mut h = H::offline();
    h.m.set_probes(true, Sel::None);
    h.node(900, 0xa0, "infer", "/");
    h.cuda_mem(900, T0, ORMA_CUDA_HOST_REGISTER, 300 * US, MIB, (reg, 0), 0);
    h.cuda_mem(900, T0 + MS, ORMA_CUDA_ALLOC, 10 * US, 4 * MIB, (dev, 0), 0);
    h.cuda_mem(
        900,
        T0 + 2 * MS,
        ORMA_CUDA_ALLOC_HOST,
        10 * US,
        2 * MIB,
        (host, 0),
        0,
    );
    // From inside the registration, synchronous: 1 MiB in 100 us.
    let at = (dev, reg + 64);
    h.cuda_mem(900, T0 + 3 * MS, ORMA_CUDA_MEMCPY, 100 * US, MIB, at, DH);
    // From memory no call made, asynchronous: the driver stages it before returning.
    let at = (dev, 0x90_0000);
    h.cuda_mem(
        900,
        T0 + 4 * MS,
        ORMA_CUDA_MEMCPY_ASYNC,
        500 * US,
        MIB,
        at,
        DH,
    );
    h.cuda_mem(
        900,
        T0 + 5 * MS,
        ORMA_CUDA_MEMCPY,
        20 * US,
        MIB,
        (dev, dev),
        DD,
    );
    // Unified addresses: in the device allocation, and nowhere known.
    h.cuda_mem(
        900,
        T0 + 6 * MS,
        ORMA_CUDA_MEMCPY,
        20 * US,
        64,
        (dev + 8, host),
        0,
    );
    h.cuda_mem(
        900,
        T0 + 7 * MS,
        ORMA_CUDA_MEMCPY,
        20 * US,
        64,
        (dev, 0x5555),
        0,
    );
    // Unregistered, the same host memory is pageable.
    h.cuda_mem(
        900,
        T0 + 8 * MS,
        ORMA_CUDA_HOST_UNREGISTER,
        50 * US,
        0,
        (reg, 0),
        0,
    );
    h.cuda_mem(
        900,
        T0 + 9 * MS,
        ORMA_CUDA_MEMCPY,
        400 * US,
        MIB,
        (dev, reg),
        DH,
    );
    // A process whose earlier memory calls went by unrecorded.
    h.node(901, 0xb0, "late", "/");
    let unseen = DH | ORMA_CUDA_UNSEEN;
    h.cuda_mem(
        901,
        T0,
        ORMA_CUDA_MEMCPY,
        100 * US,
        MIB,
        (dev, 0x90_0000),
        unseen,
    );
    let w = h.window(T0 + W);

    let p = process(&w, 900).cuda.clone().unwrap();
    let kinds: Vec<_> = p
        .copies
        .iter()
        .map(|c| (c.kind, c.calls_hz, c.bps))
        .collect();
    let mib = MIB as f64;
    assert_eq!(
        kinds,
        [
            (CopyKind::Pageable, 2.0, 2.0 * mib),
            (CopyKind::Pinned, 2.0, mib + 64.0),
            (CopyKind::Device, 1.0, mib),
            (CopyKind::Unknown, 1.0, 64.0),
        ]
    );
    let pageable = &p.copies[0];
    assert_eq!(pageable.async_call_mean_ns, Some(500 * US));
    assert_eq!(pageable.sync_gbps, Some(mib / (400 * US) as f64));
    let pinned = &p.copies[1];
    assert_eq!(pinned.sync_gbps, Some((mib + 64.0) / (120 * US) as f64));
    assert_eq!(pinned.async_call_mean_ns, None);
    let pin = p.pinned.unwrap();
    assert_eq!(
        (
            pin.register_hz,
            pin.unregister_hz,
            pin.host_alloc_hz,
            pin.host_free_hz
        ),
        (1.0, 1.0, 1.0, 0.0)
    );
    assert_eq!(pin.register.unwrap().max_ns, 300 * US);
    assert_eq!(
        (pin.pinned_bytes, pin.ranges_full, pin.unseen),
        (2 * MIB, 0, false)
    );
    assert_eq!(p.alloc_hz, 2.0, "device and host allocs");

    let late = process(&w, 901).cuda.clone().unwrap();
    assert_eq!(late.copies[0].kind, CopyKind::Unknown);
    assert!(late.pinned.unwrap().unseen);
}

#[test]
fn sync_flow_counts_a_dual_publish_once() {
    let mut h = H::offline();
    h.node(700, 0xf0, "filter", "/");
    h.subscription(700, 0x10, 0xf0, "/scan");
    h.publisher(700, 0x20, 0xf0, 0x21, "/scan_f");
    for i in 0..10u64 {
        let t = T0 + i * 10 * MS;
        h.take(700, 701, t, 0x11, 0, wall(t));
        h.start(700, 701, t + US, 0x13, false);
        let p = orma_ev_publish {
            publisher: 0x20,
            message: 2,
            stamp: wall(t),
        };
        h.ev(700, 701, t + 99 * US, ORMA_EV_RCLCPP_INTRA_PUBLISH, p, &[]);
        h.publish(700, 701, t + 100 * US, 0x20, 0x21, 1 + i as i64, wall(t));
        h.end(700, 701, t + 200 * US, 0x13);
    }
    let w = h.window(T0 + W);
    let sync = flows(&w, FlowKind::Sync);
    assert_eq!(sync.len(), 1);
    assert_eq!(
        (sync[0].count, sync[0].input.as_str()),
        (10, "topic:ros:/scan")
    );
    assert_eq!(sync[0].dwell.as_ref().unwrap().max_ns, 100 * US);
    assert_eq!(flows(&w, FlowKind::Stamp)[0].count, 10);
    assert_eq!(topic(&w, "topic:ros:/scan_f").pub_hz, Some(10.0));
}

/// Humble: `rcl_publish` carries the handle and stamp, `rmw_publish(message)` has neither, so
/// the hop is the take's wall time minus the DDS source timestamp, and loss is by count.
#[test]
fn rcl_publish_abi_hops_and_counts() {
    let mut h = H::offline();
    h.node(800, 0xa0, "talker", "/");
    h.publisher(800, 0x81, 0xa0, 0x82, "/h");
    h.node(900, 0xc0, "listener", "/");
    h.subscription(900, 0x90, 0xc0, "/h");
    for i in 0..10u64 {
        let t = T0 + i * 10 * MS;
        let p = orma_ev_publish {
            publisher: 0x81,
            message: 1,
            stamp: wall(t),
        };
        h.ev(800, 800, t, ORMA_EV_RCL_PUBLISH, p, &[]);
        let p = orma_ev_rmw_publish_rcl {
            message: 1,
            stamp: wall(t),
        };
        h.ev(800, 800, t + 1, ORMA_EV_RMW_PUBLISH_RCL, p, &[]);
        if i != 4 {
            h.take(900, 900, t + 40 * US, 0x91, (t + REAL) as i64, wall(t));
        }
    }
    let w = h.window(T0 + W);
    let t = topic(&w, "topic:ros:/h");
    assert_eq!(t.pub_hz, Some(10.0));
    let hop = t.hop.as_ref().unwrap();
    assert_eq!((hop.n, hop.max_ns, hop.mean_ns), (9, 40 * US, 40 * US));
    let s = sub(&w, "topic:ros:/h", 900);
    assert_eq!((s.lost, s.recv_hz), (Some(1), Some(9.0)));
    let p = w.processes.iter().find(|p| p.pid == 800).unwrap();
    assert!(p.ros.is_none());
}

/// Four composable nodes on one executor thread; node i's timer runs i x 0.5 ms of CPU every
/// 10 ms. Node 2 also sleeps 2 ms inside its callback. CPU splits 1:2:3:4 and the sleep counts
/// only as wall time; nodes plus the shared bucket equal the process.
#[test]
fn per_node_cpu_in_a_single_threaded_container() {
    let mut h = H::offline();
    let (pid, tid) = (1000u32, 1000u32);
    for i in 1..=4u64 {
        h.node(pid, 0x100 + i, &format!("n{i}"), "/");
        h.timer(pid, 0x300 + i, 10 * MS as i64, 0x100 + i, 0x200 + i);
    }
    h.m.thread_cpu(pid, tid, 0);
    for k in 0..100u64 {
        let base = T0 + k * 10 * MS;
        h.switch(0, 0, base, tid);
        let p = orma_ev_rcl_wait_exit {
            wait_set: 0x400,
            ret: 0,
            pad: 0,
        };
        h.ev(pid, tid, base, ORMA_EV_RCL_WAIT_EXIT, p, &[]);
        let mut t = base + 100 * US;
        for i in 1..=4u64 {
            let busy = i * 500 * US;
            h.start(pid, tid, t, 0x200 + i, false);
            if i == 2 {
                h.switch(pid, tid, t + busy / 2, 0);
                h.switch(0, 0, t + busy / 2 + 2 * MS, tid);
                t += 2 * MS;
            }
            t += busy;
            h.end(pid, tid, t, 0x200 + i);
        }
        let p = orma_ev_rcl_wait_enter {
            wait_set: 0x400,
            timeout: -1,
        };
        h.ev(pid, tid, t + 100 * US, ORMA_EV_RCL_WAIT_ENTER, p, &[]);
        h.switch(pid, tid, t + 100 * US, 0);
    }
    h.m.thread_cpu(pid, tid, 520 * MS);
    let w = h.window(T0 + W);
    let cpu = |i: u64| {
        let id = format!("n:{pid}:0:{:x}", 0x100 + i);
        w.nodes.iter().find(|n| n.id == id).unwrap()
    };
    for i in 1..=4u64 {
        let n = cpu(i);
        assert_eq!(n.cpu_source, CpuSource::Sched);
        assert!((n.cpu_pct.unwrap() - 5.0 * i as f64).abs() < 1e-9, "{n:?}");
    }
    assert!((cpu(2).busy_pct.unwrap() - 30.0).abs() < 1e-9);
    let p = w.processes.iter().find(|p| p.pid == pid).unwrap();
    assert!((p.cpu_pct.unwrap() - 52.0).abs() < 1e-9);
    let nodes: f64 = (1..=4).map(|i| cpu(i).cpu_pct.unwrap()).sum();
    assert!((nodes + p.shared_cpu_pct.unwrap() - p.cpu_pct.unwrap()).abs() < 1e-9);
    assert!((p.shared_cpu_pct.unwrap() - 2.0).abs() < 1e-9);
    let th = w.threads.iter().find(|t| t.tid == tid).unwrap();
    assert!(th.bucket.starts_with("executor:e:1000:0:"), "{}", th.bucket);
    assert!((th.cpu_pct.unwrap() - 52.0).abs() < 1e-9);
    assert!((th.in_callback_cpu_pct.unwrap() - 50.0).abs() < 1e-9);
    let c2 = cb(&w, pid, 0x202);
    assert_eq!(c2.oncpu_mean_ns, Some(MS));
    assert_eq!(c2.duration.as_ref().unwrap().max_ns, 3 * MS);
}

/// `component_container_isolated`: a thread per node, so each thread's CPU outside callbacks is
/// its node's too.
#[test]
fn per_node_cpu_with_a_thread_per_node() {
    let mut h = H::offline();
    let pid = 1100u32;
    for i in 1..=2u64 {
        let tid = pid + i as u32;
        h.node(pid, 0x100 + i, &format!("n{i}"), "/");
        h.timer(pid, 0x300 + i, 10 * MS as i64, 0x100 + i, 0x200 + i);
        h.m.thread_cpu(pid, tid, 0);
        for k in 0..10u64 {
            let t = T0 + k * 10 * MS;
            h.cb(pid, tid, t, t + i * MS, 0x200 + i);
        }
        h.m.thread_cpu(pid, tid, 10 * i * MS + 3 * MS);
    }
    let w = h.window(T0 + W);
    for i in 1..=2u64 {
        let id = format!("n:{pid}:0:{:x}", 0x100 + i);
        let n = w.nodes.iter().find(|n| n.id == id).unwrap();
        assert_eq!(n.cpu_source, CpuSource::WallBound);
        assert!(
            (n.cpu_pct.unwrap() - (i as f64 + 0.3)).abs() < 1e-9,
            "{n:?}"
        );
        let th = w.threads.iter().find(|t| t.tid == pid + i as u32).unwrap();
        assert_eq!(th.bucket, format!("node:{id}"));
    }
    let p = w.processes.iter().find(|p| p.pid == pid).unwrap();
    assert_eq!(p.shared_cpu_pct, Some(0.0));
}

/// Layout 11 puts the ROS domain after the version; the key is read past it.
#[test]
fn flux_channels_of_one_type_on_two_keys_are_two_topics() {
    let mut h = H::offline();
    h.node(1200, 0x1, "cams", "/");
    for (channel, prefix, key, commits) in [
        (0xa1u64, "/flux.v6.", "cam0", 10u64),
        (0xa2, "/flux.v11.d70.", "cam1", 5),
    ] {
        let segment = format!("{prefix}.{key}.image.0123456789abcdef.e0");
        let init = orma_ev_flux_channel_init {
            channel,
            dev: 7,
            ino: channel,
            publisher: 1,
            slot_count: 4,
            slot_size: 4096,
            stamp_offset: 0,
        };
        h.ev(
            1200,
            1200,
            INIT + 2,
            ORMA_EV_FLUX_CHANNEL_INIT,
            init,
            &[segment.as_bytes()],
        );
        for i in 1..=commits {
            let t = T0 + i * 10 * MS;
            let p = orma_ev_flux_commit {
                channel,
                ticket: i,
                nbytes: 1000,
                stamp: wall(t),
                slot: 0,
                woke: 0,
            };
            h.ev(1200, 1200, t, ORMA_EV_FLUX_COMMIT, p, &[]);
        }
    }
    let w = h.window(T0 + W);
    assert_eq!(
        topic(&w, "topic:flux:/cam0/image:0123456789abcdef").pub_hz,
        Some(10.0)
    );
    assert_eq!(
        topic(&w, "topic:flux:/cam1/image:0123456789abcdef").pub_hz,
        Some(5.0)
    );
}

#[test]
fn flux_pairs_by_segment_and_ticket_and_counts_its_own_losses() {
    let mut h = H::offline();
    let signpost = "/flux.v6..image.0123456789abcdef";
    let segment = format!("{signpost}.e0");
    h.node(1200, 0x1, "cam", "/");
    let ch = |channel, publisher| orma_ev_flux_channel_init {
        channel,
        dev: 7,
        ino: 9,
        publisher,
        slot_count: 4,
        slot_size: 4096,
        stamp_offset: 0,
    };
    h.ev(
        1200,
        1200,
        INIT + 2,
        ORMA_EV_FLUX_CHANNEL_INIT,
        ch(0xa1, 1),
        &[segment.as_bytes()],
    );
    let ep = |endpoint, role| orma_ev_flux_endpoint_init {
        endpoint,
        fingerprint: 0x0123_4567_89ab_cdef,
        role,
        lang: 0,
    };
    let strs = |node: &'static str| [node.as_bytes(), b"/image".as_slice(), signpost.as_bytes()];
    h.ev(
        1200,
        1200,
        INIT + 3,
        ORMA_EV_FLUX_ENDPOINT_INIT,
        ep(0xe1, 0),
        &strs("/cam"),
    );
    for pid in [1300u32, 1400] {
        h.node(pid, 0x1, "viewer", "/");
        h.ev(
            pid,
            pid,
            INIT + 2,
            ORMA_EV_FLUX_CHANNEL_INIT,
            ch(0xb1, 0),
            &[segment.as_bytes()],
        );
        h.ev(
            pid,
            pid,
            INIT + 3,
            ORMA_EV_FLUX_ENDPOINT_INIT,
            ep(0xe2, 1),
            &strs("/viewer"),
        );
    }
    for i in 1..=20u64 {
        let t = T0 + i * 10 * MS;
        let p = orma_ev_flux_commit {
            channel: 0xa1,
            ticket: i,
            nbytes: 1000,
            stamp: wall(t),
            slot: 0,
            woke: 1,
        };
        h.ev(1200, 1200, t, ORMA_EV_FLUX_COMMIT, p, &[]);
        for (k, pid) in [1300u32, 1400].into_iter().enumerate() {
            if pid == 1400 && (i == 5 || i == 6) {
                continue;
            }
            let at = t + (20 + 10 * k as u64) * US;
            let p = orma_ev_flux_wake {
                executor: 0xee,
                result: 1,
                entry: 1,
            };
            h.ev(pid, pid, at - 5 * US, ORMA_EV_FLUX_WAKE, p, &[]);
            let p = orma_ev_flux_callback_start {
                executor: 0xee,
                endpoint: 0xe2,
                entry: 1,
                pad: 0,
            };
            h.ev(pid, pid, at - 2 * US, ORMA_EV_FLUX_CALLBACK_START, p, &[]);
            let p = orma_ev_flux_take {
                channel: 0xb1,
                ticket: i,
                lost: u64::from(pid == 1400 && i >= 7) * 2,
                stamp: wall(t),
                slot: 0,
                pad: 0,
            };
            h.ev(pid, pid, at, ORMA_EV_FLUX_TAKE, p, &[]);
            let p = orma_ev_flux_callback_end {
                executor: 0xee,
                channel: 0xb1,
                entry: 1,
                delivered: 1,
            };
            h.ev(
                pid,
                pid,
                at + 50 * US,
                ORMA_EV_FLUX_CALLBACK_END,
                p,
                &[segment.as_bytes()],
            );
        }
    }
    let claim = orma_ev_flux_claim {
        channel: 0xa1,
        slot: ORMA_FLUX_NO_SLOT,
        result: ORMA_FLUX_CLAIM_BACKPRESSURE,
        loan: 0,
        pad: 0,
    };
    h.ev(1200, 1200, T0 + 500 * MS, ORMA_EV_FLUX_CLAIM, claim, &[]);
    let drop = orma_ev_flux_record_drop {
        channel: 0xa1,
        ticket: 0,
        count: 3,
        reason: ORMA_FLUX_RECORD_CACHE_FULL,
    };
    h.ev(
        1200,
        1200,
        T0 + 600 * MS,
        ORMA_EV_FLUX_RECORD_DROP,
        drop,
        &[],
    );
    // A wedged GPU: the claim and the loan fail with their GPU_WEDGED results, counted as
    // publish drops, and the process carries the CUresult.
    let claim = orma_ev_flux_claim {
        result: ORMA_FLUX_CLAIM_GPU_WEDGED,
        ..claim
    };
    h.ev(1200, 1200, T0 + 700 * MS, ORMA_EV_FLUX_CLAIM, claim, &[]);
    let loan_end = orma_ev_flux_loan_end {
        channel: 0xa1,
        slot: 0,
        result: ORMA_FLUX_LOAN_GPU_WEDGED,
    };
    h.ev(
        1200,
        1200,
        T0 + 710 * MS,
        ORMA_EV_FLUX_LOAN_END,
        loan_end,
        &[],
    );
    // A held commit that gave its slot up is a publish drop; one of a failed callback is not.
    for (at, reason) in [
        (712, ORMA_FLUX_HELD_DROP_NO_SLOT),
        (714, ORMA_FLUX_HELD_DROP_CALLBACK_FAILED),
    ] {
        let drop = orma_ev_flux_held_drop {
            channel: 0xa1,
            slot: 0,
            reason,
        };
        h.ev(1200, 1200, T0 + at * MS, ORMA_EV_FLUX_HELD_DROP, drop, &[]);
    }
    let wedged = orma_ev_flux_gpu_wedged {
        result: 700,
        pad: 0,
    };
    h.ev(
        1200,
        1200,
        T0 + 720 * MS,
        ORMA_EV_FLUX_GPU_WEDGED,
        wedged,
        &[],
    );
    let w = h.window(T0 + W);
    let p = w.processes.iter().find(|p| p.pid == 1200).unwrap();
    assert_eq!(p.flux_gpu_wedged, Some(700));
    let id = "topic:flux:/image:0123456789abcdef";
    let t = topic(&w, id);
    assert_eq!(t.pub_hz, Some(20.0));
    assert_eq!(t.bw_bps, Some(20_000.0));
    assert_eq!(t.hop.as_ref().unwrap().n, 38);
    assert_eq!(
        (t.drops.publish, t.drops.record, t.drops.ambiguous),
        (Some(4), Some(3), None)
    );
    assert_eq!(t.publishers, vec!["n:1200:0:1".to_string()]);
    // The stamps are the commit times, so the age is 0 at the commit and the take delay after.
    assert_eq!(t.age_pub.as_ref().unwrap().max_ns, 0);
    assert_eq!(t.age_take.as_ref().unwrap().max_ns, 30 * US);
    let a = sub(&w, id, 1300);
    assert_eq!((a.lost, a.hop.as_ref().unwrap().max_ns), (Some(0), 20 * US));
    assert_eq!(a.wake.as_ref().unwrap().max_ns, 15 * US);
    let b = sub(&w, id, 1400);
    assert_eq!((b.lost, b.recv_hz), (Some(2), Some(18.0)));
    let c = w
        .callbacks
        .iter()
        .find(|c| c.id == "c:1300:0:flux:ee:1")
        .unwrap();
    assert_eq!(
        (c.kind, c.node.as_deref()),
        (CallbackKind::Flux, Some("n:1300:0:1"))
    );
    assert_eq!(c.topic.as_deref(), Some(id));
    assert_eq!(c.dispatch.as_ref().unwrap().max_ns, 3 * US);
}

#[test]
fn a_late_attached_take_names_the_next_callback() {
    let mut h = H::offline();
    let p = orma_ev_rmw_topic { rmw_handle: 0x77 };
    h.ev(
        1500,
        1500,
        T0,
        ORMA_EV_RMW_SUBSCRIPTION_TOPIC,
        p,
        &[b"/late"],
    );
    h.take(1500, 1500, T0 + MS, 0x77, 0, 0);
    h.cb(1500, 1500, T0 + MS + US, T0 + 2 * MS, 0x99);
    let w = h.window(T0 + W);
    let c = cb(&w, 1500, 0x99);
    assert_eq!(
        (c.kind, c.topic.as_deref(), c.node.as_ref()),
        (CallbackKind::Sub, Some("topic:ros:/late"), None)
    );
    assert!(w.processes.iter().find(|p| p.pid == 1500).unwrap().cold);
}

impl H {
    #[allow(clippy::too_many_arguments)]
    fn owner(
        &mut self,
        pid: u32,
        t: u64,
        kind: u32,
        callback: u64,
        object: u64,
        node: u64,
        fqn: &str,
    ) {
        let p = orma_ev_rclcpp_callback_owner {
            callback,
            object,
            handle: object + 1,
            node,
            kind,
            pad: 0,
        };
        let fqn = fqn.as_bytes();
        self.ev(pid, pid, t, ORMA_EV_RCLCPP_CALLBACK_OWNER, p, &[fqn]);
    }
}

/// A process ormad attached to late: its callbacks have no node until ormad reads the executor,
/// and the subscription moves from the process to the node.
#[test]
fn an_executor_read_names_the_callbacks_of_a_late_attached_process() {
    let mut h = H::offline();
    let p = orma_ev_rmw_topic { rmw_handle: 0x77 };
    h.ev(
        1600,
        1600,
        T0,
        ORMA_EV_RMW_SUBSCRIPTION_TOPIC,
        p,
        &[b"/late"],
    );
    h.take(1600, 1600, T0 + MS, 0x77, 0, 0);
    h.cb(1600, 1600, T0 + MS + US, T0 + 2 * MS, 0x99);
    h.cb(1600, 1600, T0 + 3 * MS, T0 + 4 * MS, 0x55);
    let w = h.window(T0 + W);
    assert_eq!(cb(&w, 1600, 0x99).node, None);
    assert_eq!(h.m.unowned(), [1600].into());

    let t = T0 + W;
    h.take(1600, 1600, t + MS, 0x77, 0, 0);
    h.owner(
        1600,
        t + MS + US,
        ORMA_OWNER_SUBSCRIPTION,
        0x99,
        0x500,
        0x10,
        "/ns/listener",
    );
    h.cb(1600, 1600, t + MS + US, t + 2 * MS, 0x99);
    h.owner(
        1600,
        t + 3 * MS,
        ORMA_OWNER_TIMER,
        0x55,
        0x600,
        0x10,
        "/ns/listener",
    );
    h.cb(1600, 1600, t + 3 * MS, t + 4 * MS, 0x55);
    h.take(1600, 1600, t + 5 * MS, 0x77, 0, 0);
    h.cb(1600, 1600, t + 5 * MS + US, t + 6 * MS, 0x99);
    let w = h.window(t + W);
    let node = &w.nodes.iter().find(|n| n.fqn == "/ns/listener").unwrap().id;
    let (s, tm) = (cb(&w, 1600, 0x99), cb(&w, 1600, 0x55));
    assert_eq!(
        (s.kind, s.topic.as_deref(), s.node.as_ref()),
        (CallbackKind::Sub, Some("topic:ros:/late"), Some(node))
    );
    assert_eq!(
        (tm.kind, tm.node.as_ref()),
        (CallbackKind::Timer, Some(node))
    );
    let subs: Vec<_> = w.subscriptions.iter().map(|s| s.node.as_str()).collect();
    assert_eq!(subs, [node.as_str()]);
    assert_eq!(sub(&w, "topic:ros:/late", 1600).recv_hz, Some(2.0));
    assert!(h.m.unowned().is_empty());
}

#[test]
fn ormad_reads_the_executor_for_an_unnamed_callback_only_for_a_while() {
    let mut h = H::offline();
    h.cb(1700, 1700, T0 + MS, T0 + 2 * MS, 0x99);
    h.window(T0 + W);
    assert_eq!(h.m.unowned(), [1700].into());
    h.window(T0 + 11 * W);
    assert!(h.m.unowned().is_empty());
}

/// The live model takes the uprobe and `LD_PRELOAD` methods' callback times from their aggregate
/// tables and leaves the records to pairing; it reads `/proc` of a real process (this one).
/// rclpy and `rclcpp::spin_some` build a new wait set for every wait: one thread's waits are one
/// executor, and threads that share a wait set (`MultiThreadedExecutor`) still share it.
#[test]
fn fresh_wait_sets_of_one_thread_are_one_executor() {
    let mut h = H::offline();
    let (py, worker) = (500u32, 501u32);
    for i in 0..100u64 {
        let t = T0 + i * 5 * MS;
        h.wait(py, py, t, t + MS, 0x1000 + i * 0x40);
        h.start(py, py, t + MS + 10 * US, 0x77, false);
        h.end(py, py, t + 2 * MS, 0x77);
    }
    for (tid, t) in [(py + 10, T0), (worker, T0 + MS)] {
        h.wait(600, tid, t, t + MS, 0xabc);
    }
    let w = h.window(T0 + W);
    let mine: Vec<_> = w
        .executors
        .iter()
        .filter(|e| e.id.starts_with(&format!("e:{py}:")))
        .collect();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].wait.as_ref().unwrap().n, 100);
    assert!(mine[0].id.ends_with(":1000"));
    assert_eq!(mine[0].callbacks, vec![cb(&w, py, 0x77).id.clone()]);
    let shared: Vec<_> = w
        .executors
        .iter()
        .filter(|e| e.id.starts_with("e:600:"))
        .collect();
    assert_eq!(shared.len(), 1);
    assert_eq!(shared[0].wait.as_ref().unwrap().n, 2);
}

/// Preload and eBPF key a thread's ROS wait rows by its first wait set; rows with other keys
/// (a reader that attached after that wait) still land on the thread's executor.
#[test]
fn wait_rows_of_one_thread_are_one_executor() {
    let pid = std::process::id();
    let mut m = Model::live();
    let mut hist = vec![0; orma_common::BUCKETS];
    hist[orma_common::bucket(MS)] = 1;
    let rows: Vec<_> = (0..50u64)
        .map(|i| Aggregate {
            pid,
            tid: pid,
            kind: ORMA_AGG_WAIT,
            src: ORMA_SRC_ROS,
            entry: 0,
            key: 0x2000 + i * 0x40,
            count: 1,
            sum: MS,
            max: MS,
            hist: hist.clone(),
        })
        .collect();
    m.aggregates(Method::Preload, &rows);
    let w = m.window(T0 + W, T0 + W + REAL, W, true);
    let mine: Vec<_> = w
        .executors
        .iter()
        .filter(|e| e.id.starts_with(&format!("e:{pid}:")))
        .collect();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].wait.as_ref().unwrap().n, 50);
}

#[test]
fn live_model_takes_callback_times_from_aggregates() {
    let pid = std::process::id();
    let mut m = Model::live();
    m.set_sched(Sel::All);
    let mut hist = vec![0; orma_common::BUCKETS];
    hist[orma_common::bucket(3 * MS)] = 4;
    let row = |kind, sum| Aggregate {
        pid,
        tid: pid,
        kind,
        src: ORMA_SRC_ROS,
        entry: 0,
        key: 0x55,
        count: 4,
        sum,
        max: 3 * MS,
        hist: hist.clone(),
    };
    m.aggregates(
        Method::Preload,
        &[
            row(ORMA_AGG_CALLBACK, 12 * MS),
            row(ORMA_AGG_OFFCPU, 4 * MS),
        ],
    );
    let mut batch = Vec::new();
    let p = orma_ev_callback_start {
        callback: 0x55,
        is_intra_process: 0,
        pad: 0,
    };
    records::encode_positioned(&mut batch, pid, pid, ORMA_EV_CALLBACK_START, T0, &p, &[]);
    let p = orma_ev_handle { handle: 0x55 };
    records::encode_positioned(&mut batch, pid, pid, ORMA_EV_CALLBACK_END, T0 + MS, &p, &[]);
    for r in records::positioned(&batch) {
        m.record(Method::Preload, &r.unwrap());
    }
    let w = m.window(T0 + W, T0 + W + REAL, W, true);
    let st = procfs::stat(pid).unwrap().starttime();
    let c = w
        .callbacks
        .iter()
        .find(|c| c.id == format!("c:{pid}:{st}:ros:55"))
        .unwrap();
    assert_eq!((c.hz, c.oncpu_mean_ns), (Some(4.0), Some(2 * MS)));
    assert_eq!(c.duration.as_ref().unwrap().n, 4);
    let p = w.processes.iter().find(|p| p.pid == pid).unwrap();
    assert!(!p.exited && p.rss_bytes.is_some() && !p.threads.is_empty());
    assert!(w.hists.unwrap().contains_key(&c.id));
}

/// The window a process exits in does not repeat its last memory reading.
#[test]
fn an_exited_process_has_no_memory() {
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let pid = child.id();
    let mut m = Model::live();
    let row = Aggregate {
        pid,
        tid: pid,
        kind: ORMA_AGG_CALLBACK,
        src: ORMA_SRC_ROS,
        entry: 0,
        key: 0x55,
        count: 1,
        sum: MS,
        max: MS,
        hist: vec![0; orma_common::BUCKETS],
    };
    m.aggregates(Method::Preload, &[row]);
    let w = m.window(T0 + W, T0 + W + REAL, W, true);
    let p = w.processes.iter().find(|p| p.pid == pid).unwrap();
    assert!(!p.exited && p.rss_bytes.is_some());
    child.kill().unwrap();
    child.wait().unwrap();
    let w = m.window(T0 + 2 * W, T0 + 2 * W + REAL, W, true);
    let p = w.processes.iter().find(|p| p.pid == pid).unwrap();
    assert!(p.exited);
    assert_eq!(
        (p.rss_bytes, p.rss_anon_bytes, p.pss_bytes),
        (None, None, None)
    );
}

/// A measured process that ends partway into a window leaves `hot` before the window closes; its
/// callbacks up to its end still count.
#[test]
fn a_process_that_ends_in_a_window_keeps_its_rates() {
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let pid = child.id();
    let mut m = Model::live();
    m.set_hot(Sel::pids([pid]));
    let row = |count| Aggregate {
        pid,
        tid: pid,
        kind: ORMA_AGG_CALLBACK,
        src: ORMA_SRC_ROS,
        entry: 0,
        key: 0x55,
        count,
        sum: count * MS,
        max: MS,
        hist: vec![0; orma_common::BUCKETS],
    };
    m.aggregates(Method::Preload, &[row(1)]);
    m.window(T0 + W, T0 + W + REAL, W, true);
    m.aggregates(Method::Preload, &[row(4)]);
    child.kill().unwrap();
    child.wait().unwrap();
    m.set_hot(Sel::None);
    let w = m.window(T0 + 2 * W, T0 + 2 * W + REAL, W, true);
    let c = w
        .callbacks
        .iter()
        .find(|c| c.id.ends_with(":ros:55"))
        .unwrap();
    assert_eq!(c.hz, Some(4.0));
    assert!(w.processes.iter().any(|p| p.pid == pid && p.exited));
}

#[inline(never)]
fn a_function_to_name() -> u64 {
    std::hint::black_box(7)
}

#[test]
fn code_addresses_resolve_through_maps_and_elf_symbols() {
    assert_eq!(a_function_to_name(), 7);
    let addr = a_function_to_name as fn() -> u64 as usize as u64;
    let name = Resolver::default()
        .resolve(std::process::id(), &[0x10, addr])
        .expect("a symbol");
    assert!(name.contains("a_function_to_name"), "{name}");
}

#[test]
fn std_function_names_shorten_to_their_callable() {
    let long = "std::_Function_handler<void (std::shared_ptr<sensor_msgs::msg::Imu_<std::allocator<void> > >), ImuSub::ImuSub()::{lambda(std::shared_ptr<sensor_msgs::msg::Imu_<std::allocator<void> > >)#1}>::_M_invoke(std::_Any_data const&, std::shared_ptr<sensor_msgs::msg::Imu_<std::allocator<void> > >&&)";
    assert_eq!(shorten(long), "ImuSub");
    assert_eq!(shorten("Driver::on_scan(int)"), "Driver::on_scan");
    let ctor = "demo_nodes_cpp::Talker::Talker(rclcpp::NodeOptions const&)::{lambda()#1}";
    assert_eq!(shorten(ctor), "Talker");
    assert_eq!(shorten("Node::setup()::{lambda#2}"), "Node::setup");
    assert_eq!(shorten("Talker.__init__.<locals>.<lambda>"), "Talker");
    assert_eq!(shorten("Talker.timer_callback"), "Talker.timer_callback");
    assert_eq!(shorten("<lambda>"), "<lambda>");
    assert_eq!(shorten("ns::Cam::operator()(int) const"), "Cam::operator()");
    assert_eq!(shorten("tick"), "tick");
}

#[test]
fn nspid_maps_a_namespace_pid_back_to_the_host() {
    let pid = std::process::id();
    let st = procfs::stat(pid).unwrap().starttime();
    assert_eq!(procfs::host_pid(pid, st), Some(pid));
    assert_eq!(procfs::ns_pid(pid), None);
    let tid = procfs::tids(pid)[0];
    assert_eq!(procfs::host_tid(pid, tid), Some(tid));
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("orma_wp3b_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("events")).unwrap();
    dir
}

#[test]
fn analyze_reads_a_recording_and_reports_exact_tails() {
    let dir = scratch("analyze");
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../common/orma_proto/golden/meta/meta.json");
    let mut meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(golden).unwrap()).unwrap();
    meta["ros"] = serde_json::json!([]);
    meta["started"] = serde_json::json!({"mono_ns": T0, "real_ns": T0 + REAL});
    meta["methods_by_pid"] = [100, 200, 300, 400]
        .into_iter()
        .map(|p| (p.to_string(), serde_json::json!("preload")))
        .collect();
    std::fs::write(dir.join("meta.json"), meta.to_string()).unwrap();
    let line = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../common/orma_proto/golden/window_line/line.json");
    let line: serde_json::Value = serde_json::from_slice(&std::fs::read(line).unwrap()).unwrap();
    std::fs::write(dir.join("windows.jsonl"), format!("{line}\n")).unwrap();

    let mut h = H::offline();
    fan_out(&mut h, 1000);
    let header = orma_evfile_header {
        magic: ORMA_EVFILE_MAGIC,
        version: orma_common::shm::ORMA_SHM_VERSION,
        pad: 0,
    };
    let mut file = orma_common::bytes_of(&header).to_vec();
    file.extend_from_slice(&h.batch);
    std::fs::write(dir.join("events/000.ormaev"), file).unwrap();

    let report = orma_collectd::analyze::run(&dir, Vec::new(), &View::default()).unwrap();
    assert!(report.text.contains("transport hop"), "{}", report.text);
    let deliveries = std::fs::read_to_string(dir.join("analysis/deliveries.csv")).unwrap();
    assert_eq!(deliveries.lines().count(), 1 + 3000);
    let summary = std::fs::read_to_string(dir.join("analysis/summary.csv")).unwrap();
    let hop = summary
        .lines()
        .find(|l| l.starts_with("transport hop") && l.contains(CHATTER))
        .unwrap();
    let f: Vec<&str> = hop.split(',').collect();
    assert_eq!(
        f[2..],
        ["3000", "40000", "50000", "50000", "50000", "50000", ""]
    );
    let wake = summary
        .lines()
        .find(|l| l.starts_with("wake latency") && l.contains("#n:300:"))
        .unwrap();
    assert!(
        wake.ends_with(",1000,35000,35000,35000,35000,35000,"),
        "{wake}"
    );
    let callbacks = std::fs::read_to_string(dir.join("analysis/callbacks.csv")).unwrap();
    assert_eq!(callbacks.lines().count(), 1 + 3000);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn lttng_counts_are_over_the_chunk_span() {
    let mut h = H::offline();
    // Both processes are known from windows before: a process's first window has no rates.
    h.method = Method::Preload;
    h.node(600, 0xb0, "other", "/");
    h.window(T0 - W);
    h.method = Method::Lttng;
    h.node(500, 0xa0, "burner", "/");
    h.window(T0);
    for i in 0..53 {
        let t = T0 + i * 19 * MS;
        h.cb(500, 500, t, t + 2 * MS, 0xa1);
    }
    h.m.set_lttng_span(1_050 * MS);
    let c = h
        .window(T0 + W)
        .callbacks
        .iter()
        .find(|c| c.id.ends_with(":a1"))
        .cloned()
        .unwrap();
    assert!((c.hz.unwrap() - 53.0 / 1.05).abs() < 1e-9, "{:?}", c.hz);
    h.method = Method::Preload;
    h.cb(600, 600, T0 + W + MS, T0 + W + 3 * MS, 0xb1);
    h.m.set_lttng_span(1_050 * MS);
    let c = h
        .window(T0 + 2 * W)
        .callbacks
        .iter()
        .find(|c| c.id.ends_with(":b1"))
        .cloned()
        .unwrap();
    assert_eq!(c.hz, Some(1.0), "a preload process keeps the window");
}

/// A process that joins the measured set partway into a window sent nothing before that: its
/// rates start with the next window.
#[test]
fn a_process_measured_from_partway_into_a_window_has_rates_from_the_next() {
    let mut h = H::offline();
    h.m.set_hot(Sel::pids([100]));
    h.node(100, 0xa0, "talker", "/");
    h.node(200, 0xc0, "listener", "/");
    h.window(T0 + W);
    h.m.set_hot(Sel::pids([100, 200]));
    h.cb(200, 200, T0 + W + 2 * MS, T0 + W + 3 * MS, 0xc1);
    let w = h.window(T0 + 2 * W);
    assert_eq!(cb(&w, 200, 0xc1).hz, None, "joined in this window");
    h.cb(200, 200, T0 + 2 * W + 2 * MS, T0 + 2 * W + 3 * MS, 0xc1);
    let w = h.window(T0 + 3 * W);
    assert_eq!(cb(&w, 200, 0xc1).hz, Some(1.0));
    // Measured all along, but first seen in this window: its first publishes came before orma
    // knew its publishers.
    h.m.set_hot(Sel::All);
    h.cb(300, 300, T0 + 3 * W + 2 * MS, T0 + 3 * W + 3 * MS, 0xe1);
    let w = h.window(T0 + 4 * W);
    assert_eq!(cb(&w, 300, 0xe1).hz, None, "first seen in this window");
    h.cb(300, 300, T0 + 4 * W + 2 * MS, T0 + 4 * W + 3 * MS, 0xe1);
    assert_eq!(cb(&h.window(T0 + 5 * W), 300, 0xe1).hz, Some(1.0));
}

/// A topic orma knows only from a subscription has no publish rate: the publishers it does not
/// know may be publishing.
#[test]
fn a_topic_without_a_known_publisher_has_no_publish_rate() {
    let mut h = H::offline();
    h.node(200, 0xc0, "listener", "/");
    h.subscription(200, 0xd0, 0xc0, "/chatter");
    h.window(T0 + W);
    assert_eq!(topic(&h.window(T0 + 2 * W), CHATTER).pub_hz, None);
}

#[test]
fn a_process_outside_the_hot_set_has_no_rates() {
    let mut h = H::offline();
    h.m.set_hot(Sel::pids([100]));
    h.node(100, 0xa0, "talker", "/");
    h.publisher(100, 0xb0, 0xa0, 0xb1, "/chatter");
    h.node(200, 0xc0, "listener", "/");
    h.subscription(200, 0xd0, 0xc0, "/chatter");
    h.publish(100, 100, T0 + MS, 0xb0, 0xb1, 1000, wall(T0 + MS));
    h.cb(100, 100, T0 + 2 * MS, T0 + 3 * MS, 0xa1);
    h.cb(200, 200, T0 + 2 * MS, T0 + 3 * MS, 0xc1);
    let w = h.window(T0 + W);
    assert_eq!(cb(&w, 100, 0xa1).hz, Some(1.0));
    assert_eq!(cb(&w, 200, 0xc1).hz, None);
    assert_eq!(cb(&w, 200, 0xc1).duration, None);
    let method = |pid| w.processes.iter().find(|p| p.pid == pid).unwrap().method;
    assert_eq!(method(100), Some(Method::Preload));
    assert_eq!(method(200), None);
    let node = |pid| w.nodes.iter().find(|n| n.pid == pid).unwrap();
    assert!(node(100).cb_hz.is_some());
    assert_eq!((node(200).cpu_pct, node(200).cb_hz), (None, None));
    assert_eq!(topic(&w, CHATTER).pub_hz, Some(1.0));
    let s = sub(&w, CHATTER, 200);
    assert_eq!((s.recv_hz, s.lost), (None, None));
}

#[test]
fn a_topic_scales_only_its_lttng_part() {
    let mut h = H::offline();
    h.method = Method::Lttng;
    h.node(100, 0xa0, "talker", "/");
    h.publisher(100, 0xb0, 0xa0, 0xb1, "/chatter");
    h.node(200, 0xc0, "listener", "/");
    h.subscription(200, 0xd0, 0xc0, "/chatter");
    for i in 0..53 {
        let t = T0 + i * 19 * MS;
        h.publish(100, 100, t, 0xb0, 0xb1, 1000 + i as i64, wall(t));
        h.take(200, 200, t + 30 * US, 0xd1, 1000 + i as i64, wall(t));
    }
    h.feed();
    h.method = Method::Preload;
    h.node(150, 0xa0, "talker2", "/");
    h.publisher(150, 0xb0, 0xa0, 0xb1, "/chatter");
    for i in 0..50 {
        let t = T0 + i * 20 * MS + 5 * MS;
        h.publish(150, 150, t, 0xb0, 0xb1, 5000 + i as i64, wall(t));
    }
    h.m.set_lttng_span(1_050 * MS);
    let w = h.window(T0 + W);
    let t = topic(&w, CHATTER);
    assert!(
        (t.pub_hz.unwrap() - (53.0 / 1.05 + 50.0)).abs() < 1e-9,
        "{:?}",
        t.pub_hz
    );
    let s = sub(&w, CHATTER, 200);
    assert!(
        (s.recv_hz.unwrap() - 53.0 / 1.05).abs() < 1e-9,
        "{:?}",
        s.recv_hz
    );
}

fn process(w: &Window, pid: u32) -> &Process {
    w.processes.iter().find(|p| p.pid == pid).unwrap()
}

#[test]
fn cuda_calls_belong_to_the_callback_they_return_in() {
    let mut h = H::offline();
    h.m.set_probes(true, Sel::None);
    h.node(700, 0xa0, "infer", "/");
    h.timer(700, 0x50, 100 * MS as i64, 0xa0, 0x51);
    for i in 0..10 {
        let t = T0 + i * 100 * MS;
        h.start(700, 700, t, 0x51, false);
        h.cuda(700, 700, t + MS, ORMA_CUDA_MEMCPY, 200 * US, 4096, 0);
        h.cuda(700, 700, t + 2 * MS, ORMA_CUDA_LAUNCH, 10 * US, 0, 0);
        h.cuda(700, 700, t + 5 * MS, ORMA_CUDA_SYNC_STREAM, 3 * MS, 0, 0);
        h.end(700, 700, t + 6 * MS, 0x51);
        let result = if i == 0 { 2 } else { 0 };
        h.cuda(
            700,
            700,
            t + 7 * MS,
            ORMA_CUDA_ALLOC,
            50 * US,
            1 << 20,
            result,
        );
    }
    h.cb(800, 800, T0 + MS, T0 + 2 * MS, 0xb1);
    let w = h.window(T0 + W);
    assert_eq!(
        cb(&w, 700, 0x51).cuda,
        Some(CudaUse {
            calls: 30,
            launches: 10,
            memcpy_bytes: 40960,
            api_mean_ns: 200 * US + 10 * US + 3 * MS,
            sync_mean_ns: 3 * MS,
        })
    );
    let p = process(&w, 700).cuda.clone().unwrap();
    assert_eq!(
        (p.calls_hz, p.launch_hz, p.memcpy_bps, p.alloc_hz, p.errors),
        (40.0, 10.0, 40960.0, 10.0, 1)
    );
    let sync = p.sync.unwrap();
    assert_eq!((sync.n, sync.max_ns), (10, 3 * MS));
    assert_eq!(cb(&w, 800, 0xb1).cuda, None, "no CUDA call ever");
    assert_eq!(process(&w, 800).cuda, None);

    let w = h.window(T0 + 2 * W);
    let p = process(&w, 700).cuda.clone().unwrap();
    assert_eq!((p.calls_hz, p.sync), (0.0, None), "measured, none made");
    h.m.set_probes(false, Sel::None);
    let w = h.window(T0 + 3 * W);
    assert_eq!(process(&w, 700).cuda, None, "not measured");
}

#[test]
fn dds_writes_pair_with_their_rmw_publish_in_either_order() {
    let mut h = H::offline();
    h.node(100, 0xa0, "talker", "/");
    h.publisher(100, 0xb0, 0xa0, 0xb1, "/chatter");
    let publish = |h: &mut H, t: u64| {
        let p = orma_ev_publish {
            publisher: 0xb0,
            message: 1,
            stamp: 0,
        };
        h.ev(100, 100, t, ORMA_EV_RCLCPP_PUBLISH, p, &[]);
        h.ev(100, 100, t + 10 * US, ORMA_EV_RCL_PUBLISH, p, &[]);
    };
    let rmw = |h: &mut H, t: u64, ts: i64| {
        let p = orma_ev_rmw_publish {
            rmw_publisher: 0xb1,
            message: 1,
            timestamp: ts,
            stamp: 0,
        };
        h.ev(100, 100, t, ORMA_EV_RMW_PUBLISH, p, &[]);
    };
    for i in 0..5 {
        let t = T0 + i * 10 * MS;
        publish(&mut h, t);
        rmw(&mut h, t + 20 * US, 100 + i as i64);
        h.dds_write(100, 100, t + 50 * US, 20 * US);
        // A write outside any publish is not paired.
        h.dds_write(100, 100, t + 60 * US, 7 * US);
    }
    for i in 5..10 {
        let t = T0 + i * 10 * MS;
        publish(&mut h, t);
        h.dds_write(100, 100, t + 40 * US, 15 * US);
        rmw(&mut h, t + 45 * US, 100 + i as i64);
    }
    let w = h.window(T0 + W);
    let t = topic(&w, CHATTER);
    assert_eq!(t.pub_hz, Some(10.0));
    let dds = t.dds_write.clone().unwrap();
    assert_eq!((dds.n, dds.mean_ns, dds.max_ns), (10, 17_500, 20 * US));
    let to = t.pub_to_dds.clone().unwrap();
    assert_eq!((to.n, to.mean_ns, to.max_ns), (10, 27_500, 30 * US));
}

#[test]
fn rmw_calls_count_on_the_topic_and_each_subscription_that_took() {
    let mut h = H::offline();
    h.node(100, 0xa0, "talker", "/");
    h.publisher(100, 0xb0, 0xa0, 0xb1, "/chatter");
    for pid in [200, 300] {
        h.node(pid, 0xc0, "listener", "/");
        h.subscription(pid, 0xd0, 0xc0, "/chatter");
    }
    for i in 0..10 {
        let t = T0 + i * 10 * MS;
        h.publish(100, 100, t, 0xb0, 0xb1, 1000 + i as i64, 0);
        h.rmw_call(
            100,
            t + 5 * US,
            0xb1,
            400 * US,
            ORMA_RMW_CALL_PUBLISH,
            false,
        );
        for (pid, dur) in [(200, 500 * US), (300, 1500 * US)] {
            h.take(pid, pid, t + MS, 0xd1, 1000 + i as i64, 0);
            h.rmw_call(pid, t + MS + US, 0xd1, dur, ORMA_RMW_CALL_TAKE, true);
            // The executor's take after the queue is empty.
            h.rmw_call(pid, t + 2 * MS, 0xd1, 3 * US, ORMA_RMW_CALL_TAKE, false);
        }
    }
    // A handle no init named.
    h.rmw_call(
        100,
        T0 + 200 * MS,
        0x999,
        9 * MS,
        ORMA_RMW_CALL_PUBLISH,
        false,
    );
    let w = h.window(T0 + W);
    let p = topic(&w, CHATTER).rmw_publish.clone().unwrap();
    assert_eq!((p.n, p.mean_ns), (10, 400 * US));
    for (pid, dur) in [(200, 500 * US), (300, 1500 * US)] {
        let t = sub(&w, CHATTER, pid).rmw_take.clone().unwrap();
        assert_eq!((t.n, t.mean_ns, t.max_ns), (10, dur, dur));
    }
    let calls =
        h.m.take_samples()
            .into_iter()
            .filter(|s| matches!(s, Sample::RmwCall { .. }))
            .count();
    assert_eq!(calls, 30);
}

#[test]
fn fast_dds_losses_reach_the_subscription_whose_reader_was_made_on_its_thread() {
    let mut h = H::offline();
    h.m.set_loss(true);
    let made = |h: &mut H, t: u64, object: u64, kind: u32| {
        let p = orma_ev_dds_reader {
            object,
            kind,
            pad: 0,
        };
        h.ev(200, 200, t, ORMA_EV_DDS_READER, p, &[]);
    };
    // ros_discovery_info's reader, made before the first node's init, and a service's.
    made(&mut h, INIT - 20, 0x900, ORMA_DDS_READER);
    made(&mut h, INIT - 19, 0x910, ORMA_DDS_HISTORY);
    h.node(200, 0xc0, "listener", "/");
    made(&mut h, INIT + 1, 0xa00, ORMA_DDS_READER);
    let p = orma_ev_rcl_service_init {
        handle: 0xe0,
        node: 0xc0,
        rmw_handle: 0xe1,
    };
    h.ev(200, 200, INIT + 1, ORMA_EV_RCL_SERVICE_INIT, p, &[b"/srv"]);
    // rmw_fastrtps 9 gives a subscription a base reader and one of its buffer channel.
    made(&mut h, INIT + 1, 0x1000, ORMA_DDS_READER);
    made(&mut h, INIT + 1, 0x1010, ORMA_DDS_HISTORY);
    made(&mut h, INIT + 1, 0x2000, ORMA_DDS_READER);
    made(&mut h, INIT + 1, 0x2010, ORMA_DDS_HISTORY);
    h.subscription(200, 0xd0, 0xc0, "/chatter");
    h.node(300, 0xc0, "listener", "/");
    h.subscription(300, 0xd0, 0xc0, "/chatter");
    let lost = |h: &mut H, t: u64, object: u64, kind: u32, count: u32| {
        let p = orma_ev_dds_loss {
            object,
            kind,
            count,
        };
        h.ev(200, 201, t, ORMA_EV_DDS_LOSS, p, &[]);
    };
    lost(&mut h, T0 + MS, 0x1000, ORMA_DDS_READER, 3);
    for i in 0..4 {
        lost(&mut h, T0 + (2 + i) * MS, 0x2010, ORMA_DDS_HISTORY, 1);
    }
    for object in [0x900, 0xa00] {
        lost(&mut h, T0 + 8 * MS, object, ORMA_DDS_READER, 7);
    }
    lost(&mut h, T0 + 9 * MS, 0x5555, ORMA_DDS_HISTORY, 1);
    let w = h.window(T0 + W);
    let s = sub(&w, CHATTER, 200);
    assert_eq!((s.transport_lost, s.history_evicted), (Some(3), Some(4)));
    let other = sub(&w, CHATTER, 300);
    assert_eq!(
        (other.transport_lost, other.history_evicted),
        (None, None),
        "no Fast DDS reader seen"
    );
    let w = h.window(T0 + 2 * W);
    assert_eq!(sub(&w, CHATTER, 200).transport_lost, Some(0));
    h.m.set_loss(false);
    let w = h.window(T0 + 3 * W);
    assert_eq!(sub(&w, CHATTER, 200).history_evicted, None);
}

/// A take whose rmw gave `seq` of the publisher `gid`.
fn numbered(h: &mut H, pid: u32, t: u64, rmw: u64, gid: u64, seq: u64) {
    let p = orma_ev_rmw_take_seq {
        rmw_subscription: rmw,
        seq,
        publisher_0: gid,
        publisher_1: 0,
    };
    h.ev(pid, pid, t, ORMA_EV_RMW_TAKE_SEQ, p, &[]);
}

#[test]
fn skipped_publication_numbers_are_lost_messages() {
    let mut h = H::offline();
    h.m.set_loss(true);
    h.node(200, 0xc0, "listener", "/");
    h.subscription(200, 0xd0, 0xc0, "/chatter");
    h.node(300, 0xc0, "cyclone", "/");
    h.subscription(300, 0xd0, 0xc0, "/chatter");
    // Publishers orma does not observe. A: 7, 8, 10 (9 lost). B, begun late: 100, then 101 and 102
    // recorded in the other order, and 102 again. C is A restarted, under a new gid.
    for (i, (gid, seq)) in [
        (0xa, 7),
        (0xa, 8),
        (0xb, 100),
        (0xa, 10),
        (0xb, 102),
        (0xb, 101),
        (0xb, 102),
        (0xc, 1),
        (0xc, 4),
    ]
    .into_iter()
    .enumerate()
    {
        h.take(200, 200, T0 + i as u64 * MS, 0xd1, 0, 0);
        numbered(&mut h, 200, T0 + i as u64 * MS, 0xd1, gid, seq);
    }
    // Skipped just before the window's end: it waits for the next.
    numbered(&mut h, 200, T0 + W - MS, 0xd1, 0xa, 12);
    let w = h.window(T0 + W);
    let s = sub(&w, CHATTER, 200);
    assert_eq!((s.seq_lost, s.lost), (Some(3), Some(3)));
    assert_eq!(s.lost_by, Some(LostBy::Sequence));
    assert_eq!((s.recv_hz, s.loss_pct), (Some(9.0), Some(300.0 / 12.0)));
    let other = sub(&w, CHATTER, 300);
    assert_eq!((other.seq_lost, other.lost), (None, None), "no number");
    assert_eq!(other.lost_by, None, "no count, no way it was counted");
    let w = h.window(T0 + 2 * W);
    assert_eq!(sub(&w, CHATTER, 200).seq_lost, Some(1));

    // Dropped records leave a gap that no message fell into.
    h.m.add_broken(Sel::pids([200]));
    numbered(&mut h, 200, T0 + 2 * W + MS, 0xd1, 0xa, 50);
    let w = h.window(T0 + 3 * W);
    assert_eq!(sub(&w, CHATTER, 200).seq_lost, None);
    numbered(&mut h, 200, T0 + 3 * W + MS, 0xd1, 0xa, 52);
    let w = h.window(T0 + 4 * W);
    assert_eq!(sub(&w, CHATTER, 200).seq_lost, Some(1));
    h.m.set_loss(false);
    let w = h.window(T0 + 5 * W);
    assert_eq!(sub(&w, CHATTER, 200).seq_lost, None);
}

/// A callback with no take before it, from a library whose takes orma does not catch: the rate is
/// not 0 but unknown, with the reason. An intra-process message has no take to see.
#[test]
fn callbacks_without_a_take_leave_the_rate_unknown() {
    let mut h = H::offline();
    h.node(200, 0xc0, "listener", "/");
    h.subscription(200, 0xd0, 0xc0, "/chatter");
    h.cb(200, 200, T0 + MS, T0 + 2 * MS, 0xd3);
    let w = h.window(T0 + W);
    let s = sub(&w, CHATTER, 200);
    assert_eq!((s.recv_hz, s.lost, s.hop.is_none()), (None, None, true));
    let missing = &w.agent.probes_missing;
    assert_eq!(
        (missing[0].pid, missing[0].point.as_str()),
        (Some(200), "rmw_take")
    );
    h.take(200, 200, T0 + W + MS, 0xd1, 0, 0);
    h.cb(200, 200, T0 + W + 2 * MS, T0 + W + 3 * MS, 0xd3);
    let w = h.window(T0 + 2 * W);
    assert_eq!(sub(&w, CHATTER, 200).recv_hz, Some(1.0));
    assert!(w.agent.probes_missing.is_empty());
    let w = h.window(T0 + 3 * W);
    assert_eq!(sub(&w, CHATTER, 200).recv_hz, Some(0.0), "silent");
}

/// Fast DDS publishes on its own `ros_discovery_info` publisher, which no init event names and no
/// `rcl_publish` precedes: that is no sign of a late attach.
#[test]
fn an_rmw_publish_of_the_rmws_own_publisher_does_not_make_the_process_cold() {
    let mut h = H::offline();
    h.node(800, 0xa0, "talker", "/");
    let p = orma_ev_rmw_publish {
        rmw_publisher: 0xdd,
        message: 1,
        timestamp: 5,
        stamp: 0,
    };
    h.ev(800, 800, T0 + MS, ORMA_EV_RMW_PUBLISH, p, &[]);
    let w = h.window(T0 + W);
    assert!(!w.processes.iter().any(|p| p.cold));
    let p = orma_ev_publish {
        publisher: 0xee,
        message: 1,
        stamp: 0,
    };
    h.ev(800, 800, T0 + W + MS, ORMA_EV_RCL_PUBLISH, p, &[]);
    let p = orma_ev_rmw_publish {
        rmw_publisher: 0xef,
        message: 1,
        timestamp: 6,
        stamp: 0,
    };
    h.ev(800, 800, T0 + W + MS + 1, ORMA_EV_RMW_PUBLISH, p, &[]);
    let w = h.window(T0 + 2 * W);
    assert!(
        w.processes.iter().any(|p| p.cold),
        "an unknown publisher after rcl_publish"
    );
}

/// A publish whose call return orma did not see is counted, but it is not taken for the rcl ABI,
/// so no hop by another definition stands in.
#[test]
fn a_publish_without_the_rmw_point_leaves_the_hop_unknown_and_says_why() {
    let mut h = H::offline();
    h.node(800, 0xa0, "talker", "/");
    h.publisher(800, 0x81, 0xa0, 0x82, "/z");
    h.node(900, 0xc0, "listener", "/");
    h.subscription(900, 0x90, 0xc0, "/z");
    for i in 1..=4u64 {
        let t = T0 + i * 100 * MS;
        let p = orma_ev_publish {
            publisher: 0x81,
            message: 1,
            stamp: 0,
        };
        h.ev(800, 800, t, ORMA_EV_RCL_PUBLISH, p, &[]);
        h.take(900, 900, t + 20 * US, 0x91, (t + REAL) as i64, 0);
    }
    let w = h.window(T0 + W);
    let s = sub(&w, "topic:ros:/z", 900);
    assert_eq!(
        (s.hop.is_none(), s.lost, s.wake.is_none()),
        (true, None, true)
    );
    let missing = &w.agent.probes_missing;
    assert!(
        missing
            .iter()
            .any(|m| m.pid == Some(800) && m.point == "rmw_publish_ret"),
        "{missing:?}"
    );
}

/// `rmw_zenoh` 0.10 stamps each subscriber's copy of a `uint8[]` message apart, inside one publish
/// call and with no `rmw_publish` point (design 20.18.1). Each take pairs with the call by its own
/// source timestamp, even the one taken before the call returned, and a publish no subscriber took
/// is lost.
#[test]
fn takes_pair_with_the_publish_call_whose_interval_holds_their_source_timestamp() {
    let mut h = H::offline();
    h.node(800, 0xa0, "camera", "/");
    h.publisher(800, 0x81, 0xa0, 0x82, "/image");
    for pid in [900u32, 901] {
        h.node(pid, 0xc0, "viewer", "/");
        h.subscription(pid, 0x90, 0xc0, "/image");
    }
    let rcl = |h: &mut H, t: u64| {
        let p = orma_ev_publish {
            publisher: 0x81,
            message: 1,
            stamp: 0,
        };
        h.ev(800, 800, t, ORMA_EV_RCL_PUBLISH, p, &[]);
    };
    for i in 0..4u64 {
        let t = T0 + i * 100 * MS;
        let real = (t + REAL) as i64;
        rcl(&mut h, t);
        // The first copy is taken while the call still serializes the second.
        h.wait(900, 900, t - MS, t + 1100 * US, 0x9a);
        h.take(900, 900, t + 1200 * US, 0x91, real + MS as i64, 0);
        if i != 2 {
            h.wait(901, 901, t - MS, t + 2600 * US, 0x9b);
            h.take(901, 901, t + 2800 * US, 0x91, real + 2500 * US as i64, 0);
        }
        h.publish_ret(800, 800, t + 3 * MS, 0x82, (real, real + 3 * MS as i64), 0);
    }
    let w = h.window(T0 + W);
    for (pid, hop, wake) in [(900, 200 * US, 100 * US), (901, 300 * US, 100 * US)] {
        let s = sub(&w, "topic:ros:/image", pid);
        let n = if pid == 900 { 4 } else { 3 };
        assert_eq!(
            s.hop.as_ref().map(|l| (l.n, l.max_ns)),
            Some((n, hop)),
            "{pid}"
        );
        assert_eq!(
            s.wake.as_ref().map(|l| (l.n, l.max_ns)),
            Some((n, wake)),
            "{pid}"
        );
    }
    assert!(
        w.agent.probes_missing.is_empty(),
        "{:?}",
        w.agent.probes_missing
    );
    assert_eq!(topic(&w, "topic:ros:/image").drops.ambiguous, Some(0));
    let mut lost = 0;
    for k in 2..=7 {
        let w = h.window(T0 + k * W);
        lost += sub(&w, "topic:ros:/image", 901).lost.unwrap_or(0);
    }
    assert_eq!(lost, 1);
}

/// Two publishers of a topic whose calls overlap: a source timestamp inside both cannot name its
/// publish, and neither call counts as lost when nothing else takes it.
#[test]
fn a_source_timestamp_inside_calls_of_two_publishers_is_ambiguous() {
    let mut h = H::offline();
    for pid in [100u32, 102] {
        h.node(pid, 0xa0, "p", "/");
        h.publisher(pid, 0x10, 0xa0, 0x11, "/tf");
    }
    h.node(200, 0xc0, "s", "/");
    h.subscription(200, 0x30, 0xc0, "/tf");
    let real = (T0 + REAL) as i64;
    let p = orma_ev_publish {
        publisher: 0x10,
        message: 1,
        stamp: 0,
    };
    // One earlier message of the first publisher, taken alone: the subscription is connected to it.
    h.ev(100, 100, T0 - MS, ORMA_EV_RCL_PUBLISH, p, &[]);
    h.publish_ret(
        100,
        100,
        T0 - 990 * US,
        0x11,
        (real - 1_000_000, real - 990_000),
        0,
    );
    h.take(200, 200, T0 - 900 * US, 0x31, real - 995_000, 0);
    h.ev(100, 100, T0, ORMA_EV_RCL_PUBLISH, p, &[]);
    h.ev(102, 102, T0 + 10 * US, ORMA_EV_RCL_PUBLISH, p, &[]);
    h.publish_ret(100, 100, T0 + 30 * US, 0x11, (real, real + 30_000), 0);
    h.publish_ret(
        102,
        102,
        T0 + 40 * US,
        0x11,
        (real + 10_000, real + 40_000),
        0,
    );
    h.take(200, 200, T0 + 60 * US, 0x31, real + 20_000, 0);
    h.take(200, 200, T0 + 70 * US, 0x31, real + 35_000, 0);
    let w = h.window(T0 + W);
    let t = topic(&w, "topic:ros:/tf");
    assert_eq!(t.drops.ambiguous, Some(1));
    assert_eq!(t.hop.as_ref().map(|l| (l.n, l.max_ns)), Some((2, 95 * US)));
    let mut lost = 0;
    for k in 2..=7 {
        let w = h.window(T0 + k * W);
        lost += sub(&w, "topic:ros:/tf", 200).lost.unwrap();
    }
    assert_eq!(lost, 0);
}

/// Humble's `lost` is the window's publishes less its takes, so a message taken in the next window
/// reads as lost; the publication number does not.
#[test]
fn a_message_across_the_window_border_is_lost_by_count_and_not_by_number() {
    for (loss, want) in [(false, 1), (true, 0)] {
        let mut h = H::offline();
        h.m.set_loss(loss);
        h.node(800, 0xa0, "talker", "/");
        h.publisher(800, 0x81, 0xa0, 0x82, "/h");
        h.node(900, 0xc0, "listener", "/");
        h.subscription(900, 0x90, 0xc0, "/h");
        for i in 1..=10u64 {
            let t = T0 + i * 100 * MS - 10 * US;
            let p = orma_ev_publish {
                publisher: 0x81,
                message: 1,
                stamp: 0,
            };
            h.ev(800, 800, t, ORMA_EV_RCL_PUBLISH, p, &[]);
            let p = orma_ev_rmw_publish_rcl {
                message: 1,
                stamp: 0,
            };
            h.ev(800, 800, t + 1, ORMA_EV_RMW_PUBLISH_RCL, p, &[]);
            h.take(900, 900, t + 20 * US, 0x91, (t + REAL) as i64, 0);
            if loss {
                numbered(&mut h, 900, t + 21 * US, 0x91, 0xa, i);
            }
        }
        let by = if loss {
            LostBy::Sequence
        } else {
            LostBy::Count
        };
        let lost: u64 = [T0 + W, T0 + 2 * W]
            .map(|end| {
                let w = h.window(end);
                let s = sub(&w, "topic:ros:/h", 900);
                assert_eq!(s.lost_by, Some(by));
                s.lost.unwrap()
            })
            .iter()
            .sum();
        assert_eq!(lost, want, "none of 10 messages is lost");
    }
}

#[test]
fn the_actual_qos_reaches_the_publishers_and_subscriptions_made_with_it() {
    let mut h = H::offline();
    let asked = |h: &mut H, pid: u32, rmw_handle: u64, depth: u64, policy: [u32; 3]| {
        let p = orma_ev_rmw_qos {
            rmw_handle,
            depth,
            history: policy[0],
            reliability: policy[1],
            durability: policy[2],
            pad: 0,
        };
        h.ev(pid, pid, INIT + 2, ORMA_EV_RMW_QOS, p, &[]);
    };
    h.node(100, 0xa0, "talker", "/");
    asked(&mut h, 100, 0xb1, 7, [1, 1, 1]);
    h.publisher(100, 0xb0, 0xa0, 0xb1, "/chatter");
    h.node(200, 0xc0, "listener", "/");
    // Two subscriptions with one QoS are one entry; a third with another adds its own.
    for (handle, depth, reliability) in [(0xd0, 1, 2), (0xe0, 1, 2), (0xf0, 10, 1)] {
        asked(&mut h, 200, handle + 1, depth, [1, reliability, 2]);
        h.subscription(200, handle, 0xc0, "/chatter");
    }
    h.node(300, 0xc0, "late", "/");
    h.subscription(300, 0xd0, 0xc0, "/chatter");
    let qos = |depth, reliability, durability| Qos {
        history: History::KeepLast,
        depth,
        reliability,
        durability,
    };
    let w = h.window(T0 + W);
    let topic = w.topics.iter().find(|t| t.name == "/chatter").unwrap();
    assert_eq!(
        topic.publisher_qos,
        [PublisherQos {
            publisher: topic.publishers[0].clone(),
            qos: qos(7, Reliability::Reliable, Durability::TransientLocal),
        }]
    );
    assert_eq!(
        sub(&w, CHATTER, 200).qos,
        [
            qos(1, Reliability::BestEffort, Durability::Volatile),
            qos(10, Reliability::Reliable, Durability::Volatile),
        ]
    );
    assert!(sub(&w, CHATTER, 300).qos.is_empty(), "not seen made");
}

#[test]
fn cyclone_skipped_samples_reach_the_subscriptions_of_the_writers_topic_in_its_process() {
    let mut h = H::offline();
    h.m.set_loss(true);
    let endpoint = |h: &mut H, tid: u32, t: u64, object: u64, kind: u32, topic: &str| {
        let p = orma_ev_dds_endpoint {
            object,
            kind,
            pad: 0,
        };
        h.ev(200, tid, t, ORMA_EV_DDS_ENDPOINT, p, &[topic.as_bytes()]);
    };
    // ros_discovery_info's reader, made with no subscription after it.
    endpoint(
        &mut h,
        200,
        INIT - 20,
        0,
        ORMA_DDS_CYCLONE_READER,
        "ros_discovery_info",
    );
    endpoint(
        &mut h,
        200,
        INIT - 10,
        0,
        ORMA_DDS_CYCLONE_READER,
        "rt/chatter",
    );
    for pid in [200, 300] {
        h.node(pid, 0xc0, "listener", "/");
        h.subscription(pid, 0xd0, 0xc0, "/chatter");
    }
    endpoint(
        &mut h,
        201,
        INIT + 5,
        0xB0,
        ORMA_DDS_CYCLONE_BEST_EFFORT,
        "rt/chatter",
    );
    endpoint(
        &mut h,
        201,
        INIT + 6,
        0xC0,
        ORMA_DDS_CYCLONE_RELIABLE,
        "rt/chatter",
    );
    endpoint(
        &mut h,
        201,
        INIT + 7,
        0xD0,
        ORMA_DDS_CYCLONE_BEST_EFFORT,
        "rt/other",
    );
    let sample = |h: &mut H, t: u64, object: u64, seq: u64| {
        let p = orma_ev_dds_sample { object, seq };
        h.ev(200, 201, t, ORMA_EV_DDS_SAMPLE, p, &[]);
    };
    // Best effort: 7, 8, 10 and 11 skipped; 8 completing late is too old to deliver.
    for (i, seq) in [5, 6, 9, 8, 12].into_iter().enumerate() {
        sample(&mut h, T0 + (1 + i as u64) * MS, 0xB0, seq);
    }
    // Reliable: 2 and 3 skipped, 2 retransmitted; 3 counts a second after it was skipped.
    for (i, seq) in [1, 4, 2, 5].into_iter().enumerate() {
        sample(&mut h, T0 + (10 + i as u64) * MS, 0xC0, seq);
    }
    sample(&mut h, T0 + 20 * MS, 0xD0, 1);
    sample(&mut h, T0 + 21 * MS, 0xD0, 9);
    sample(&mut h, T0 + 22 * MS, 0x5555, 9);
    let w = h.window(T0 + W);
    let s = sub(&w, CHATTER, 200);
    assert_eq!((s.transport_lost, s.history_evicted), (Some(4), None));
    let other = sub(&w, CHATTER, 300);
    assert_eq!(
        (other.transport_lost, other.history_evicted),
        (None, None),
        "no Cyclone reader seen"
    );
    sample(&mut h, T0 + W + 12 * MS, 0xC0, 6);
    let w = h.window(T0 + 2 * W);
    assert_eq!(sub(&w, CHATTER, 200).transport_lost, Some(1));
    h.m.set_loss(false);
    let w = h.window(T0 + 3 * W);
    assert_eq!(sub(&w, CHATTER, 200).transport_lost, None);
}

#[test]
fn futex_waits_count_inside_the_callback_from_its_start() {
    let mut h = H::offline();
    h.m.set_probes(false, Sel::pids([900]));
    h.node(900, 0xa0, "worker", "/");
    h.timer(900, 0x50, 100 * MS as i64, 0xa0, 0x51);
    h.start(900, 900, T0 + 10 * MS, 0x51, false);
    h.futex(900, 900, T0 + 12 * MS, 4 * MS);
    h.futex(900, 900, T0 + 15 * MS, MS);
    h.end(900, 900, T0 + 20 * MS, 0x51);
    h.futex(900, 900, T0 + 30 * MS, 5 * MS);
    h.cb(950, 950, T0 + MS, T0 + 2 * MS, 0xb1);
    let w = h.window(T0 + W);
    assert_eq!(cb(&w, 900, 0x51).futex_mean_ns, Some(3 * MS));
    assert_eq!(cb(&w, 950, 0xb1).futex_mean_ns, None, "not traced");
    let th = w.threads.iter().find(|t| t.tid == 900).unwrap();
    let f = th.futex.clone().unwrap();
    assert_eq!((f.n, f.max_ns), (3, 5 * MS));
    let p = process(&w, 900);
    assert_eq!(
        p.method,
        Some(Method::Preload),
        "ormad's records keep the method"
    );
}

#[test]
fn one_name_at_two_call_sites_is_two_rows() {
    let mut h = H::offline();
    h.node(700, 0xa0, "infer", "/");
    h.timer(700, 0x50, 100 * MS as i64, 0xa0, 0x51);
    h.start(700, 700, T0, 0x51, false);
    h.span(700, 700, T0 + MS, 0x10, "step");
    h.span_end(700, 700, T0 + 2 * MS, 0x10);
    h.span(700, 700, T0 + 3 * MS, 0x20, "step");
    h.span_end(700, 700, T0 + 6 * MS, 0x20);
    h.end(700, 700, T0 + 7 * MS, 0x51);
    let w = h.window(T0 + W);
    let mut maxes: Vec<u64> = w.spans.iter().map(|s| s.duration.max_ns).collect();
    maxes.sort_unstable();
    assert_eq!(maxes, [MS, 3 * MS]);
}

#[test]
fn spans_nest_under_their_callback_and_each_other() {
    let mut h = H::offline();
    h.node(700, 0xa0, "infer", "/");
    h.timer(700, 0x50, 100 * MS as i64, 0xa0, 0x51);
    for i in 0..10 {
        let t = T0 + i * 100 * MS;
        h.start(700, 700, t, 0x51, false);
        h.span(700, 700, t + MS, 1, "pre");
        h.span(700, 700, t + 2 * MS, 2, "inner");
        h.span_end(700, 700, t + 3 * MS, 2);
        h.span_end(700, 700, t + 4 * MS, 1);
        h.span_end(700, 700, t + 5 * MS, 9);
        h.span(700, 700, t + 6 * MS, 3, "lost");
        h.span(700, 700, t + 6 * MS, 4, "outer");
        h.span(700, 700, t + 7 * MS, 5, "open");
        h.span_end(700, 700, t + 8 * MS, 4);
        h.end(700, 700, t + 9 * MS, 0x51);
    }
    h.span(700, 701, T0 + MS, 6, "idle");
    h.span_end(700, 701, T0 + 2 * MS, 6);
    let w = h.window(T0 + W);
    let row = |name: &str| w.spans.iter().find(|s| s.name == name);
    let pre = row("pre").unwrap();
    assert_eq!(pre.callback.as_deref(), Some("c:700:0:ros:51"));
    assert_eq!(pre.node.as_deref(), Some("n:700:0:a0"));
    assert_eq!((pre.parent.as_deref(), pre.hz), (None, 10.0));
    assert_eq!(pre.duration.max_ns, 3 * MS);
    let inner = row("inner").unwrap();
    assert_eq!(inner.parent.as_ref(), Some(&pre.id));
    assert_eq!((inner.duration.n, inner.duration.max_ns), (10, MS));
    let outer = row("outer").unwrap();
    assert_eq!(
        outer.parent.as_deref(),
        Some("span:700:0:lost@3#c:700:0:ros:51#")
    );
    assert!(row("lost").is_none(), "its callback ended first");
    assert_eq!(outer.duration.max_ns, 2 * MS);
    assert!(row("open").is_none(), "an end above it closed it unmatched");
    let idle = row("idle").unwrap();
    assert_eq!((idle.callback.clone(), idle.hz), (None, 1.0));
    assert_eq!(w.spans.len(), 4);
}

/// `fuse` with its node chosen for latest links.
fn fuse_latest(h: &mut H) {
    fuse(h);
    let latest = orma_collectd::model::chain::latest_nodes(&["/f.se".into()]).unwrap();
    h.m.set_flows(Vec::new(), latest);
}

#[test]
fn latest_links_only_where_the_stamp_rule_does_not() {
    let mut h = H::offline();
    fuse_latest(&mut h);
    let (s1, s2) = (wall(T0), wall(T0 + MS));
    h.take(500, 501, T0 + 10 * MS, 0x11, 0, s1);
    h.take(500, 501, T0 + 12 * MS, 0x21, 0, s2);
    h.publish(500, 502, T0 + 20 * MS, 0x30, 0x31, 0, s1);
    h.publish(500, 502, T0 + 30 * MS, 0x30, 0x31, 0, wall(T0 + 29 * MS));
    h.take(500, 501, T0 + 40 * MS, 0x21, 0, wall(T0 + 39 * MS));
    h.start(500, 501, T0 + 40 * MS + US, 0x23, false);
    h.publish(500, 501, T0 + 41 * MS, 0x30, 0x31, 0, wall(T0 + 41 * MS));
    h.end(500, 501, T0 + 42 * MS, 0x23);
    h.publish(500, 503, T0 + 50 * MS, 0x40, 0x41, 0, wall(T0 + 50 * MS));
    let w = h.window(T0 + W);
    let count = |kind, input: &str| {
        w.flows
            .iter()
            .find(|f| f.kind == kind && f.input == input && f.output == "topic:ros:/out")
            .map(|f| f.count)
    };
    assert_eq!(count(FlowKind::Stamp, "topic:ros:/in1"), Some(1));
    assert_eq!(count(FlowKind::Latest, "topic:ros:/in1"), Some(2));
    assert_eq!(count(FlowKind::Latest, "topic:ros:/in2"), Some(1));
    assert_eq!(count(FlowKind::Sync, "topic:ros:/in2"), Some(1));
    let l1 = w
        .flows
        .iter()
        .find(|f| f.kind == FlowKind::Latest && f.input == "topic:ros:/in1")
        .unwrap();
    assert_eq!(l1.dwell.as_ref().unwrap().max_ns, 31 * MS);
    assert!(l1.id.starts_with("f:latest:n:500:0:e1#"));
    assert!(
        flows(&w, FlowKind::Latest)
            .iter()
            .all(|f| f.output != "topic:ros:/out2")
    );
}

fn chain(name: &str, topics: &[&str], mode: ChainMode) -> ChainSpec {
    ChainSpec {
        name: name.into(),
        topics: topics
            .iter()
            .map(std::string::ToString::to_string)
            .collect(),
        mode,
        deadline: None,
    }
}

/// B takes `/a` and publishes `/b` while the camera's call still runs: on one CPU, B preempts the
/// camera as soon as the message is out. The call's record comes after B's, also in the window
/// after them, and so do the camera's own records inside the call.
#[test]
fn a_chain_follows_a_message_taken_before_its_publish_call_returned() {
    let mut h = H::offline();
    h.m.set_flows(vec![chain("c", &["/a", "/b"], ChainMode::Lineage)], vec![]);
    h.node(100, 0xa0, "camera", "/");
    h.publisher(100, 0xb0, 0xa0, 0xb1, "/a");
    h.node(200, 0xa0, "b", "/");
    h.subscription(200, 0x10, 0xa0, "/a");
    h.publisher(200, 0xb0, 0xa0, 0xb1, "/b");
    // The last call begins 5 ms before the window ends and returns 1 ms after.
    for t in [T0, T0 + 100 * MS, T0 + W - 5 * MS] {
        let real = (t + REAL) as i64;
        let p = orma_ev_publish {
            publisher: 0xb0,
            message: 1,
            stamp: 0,
        };
        h.ev(100, 100, t, ORMA_EV_RCL_PUBLISH, p, &[]);
        h.take(200, 200, t + MS, 0x11, real + US as i64, 0);
        h.start(200, 200, t + MS + US, 0x13, false);
        h.publish(200, 200, t + 2 * MS, 0xb0, 0xb1, real + 2 * MS as i64, 0);
        h.end(200, 200, t + 3 * MS, 0x13);
        h.dds_write(100, 100, t + 5 * MS + US, 5 * MS);
        h.publish_ret(100, 100, t + 6 * MS, 0xb1, (real, real + 6 * MS as i64), 0);
    }
    let w = h.window(T0 + W);
    let c = &w.chains[0];
    let step = c.steps[0].clone().unwrap();
    assert_eq!((step.n, step.max_ns, c.broken), (3, 2 * MS, 0));
    let a = topic(&w, "topic:ros:/a");
    let write = a.dds_write.clone().unwrap();
    assert_eq!((write.n, write.max_ns), (3, 5 * MS));
}

/// Camera (100) -> `/a` -> B (200, sync) -> `/b` -> C (300, stamp) -> `/c` -> D (400, latest)
/// -> `/d`: each message's steps are 2, 10 and 20 ms after its source publish.
fn pipeline(h: &mut H, n: u64) {
    pipeline_dropping(h, n, &[]);
}

/// `pipeline` where C publishes nothing for the messages `dropped`, and D nothing after them.
fn pipeline_dropping(h: &mut H, n: u64, dropped: &[u64]) {
    h.node(100, 0xa0, "camera", "/");
    h.publisher(100, 0xb0, 0xa0, 0xb1, "/a");
    h.node(200, 0xa0, "b", "/");
    h.subscription(200, 0x10, 0xa0, "/a");
    h.publisher(200, 0xb0, 0xa0, 0xb1, "/b");
    h.node(300, 0xa0, "c", "/");
    h.subscription(300, 0x10, 0xa0, "/b");
    h.publisher(300, 0xb0, 0xa0, 0xb1, "/c");
    h.node(400, 0xa0, "d", "/");
    h.subscription(400, 0x10, 0xa0, "/c");
    h.subscription(400, 0x20, 0xa0, "/x");
    h.publisher(400, 0xb0, 0xa0, 0xb1, "/d");
    h.timer(400, 0x50, 100 * MS as i64, 0xa0, 0x51);
    for i in 0..n {
        let t = T0 + i * 100 * MS;
        let ts = |k: i64| k * 1000 + i as i64;
        h.publish(100, 100, t, 0xb0, 0xb1, ts(1), wall(t));
        h.take(200, 200, t + MS, 0x11, ts(1), wall(t));
        h.start(200, 200, t + MS + US, 0x13, false);
        h.publish(200, 200, t + 2 * MS, 0xb0, 0xb1, ts(2), wall(t + 2 * MS));
        h.end(200, 200, t + 3 * MS, 0x13);
        h.take(300, 300, t + 3 * MS, 0x11, ts(2), wall(t + 2 * MS));
        if dropped.contains(&i) {
            continue;
        }
        h.publish(300, 301, t + 10 * MS, 0xb0, 0xb1, ts(3), wall(t + 2 * MS));
        h.take(400, 400, t + 11 * MS, 0x11, ts(3), wall(t + 2 * MS));
        h.start(400, 401, t + 20 * MS - US, 0x51, false);
        h.publish(400, 401, t + 20 * MS, 0xb0, 0xb1, ts(4), wall(t + 20 * MS));
        h.end(400, 401, t + 21 * MS, 0x51);
    }
}

#[test]
fn lineage_chains_follow_messages_through_sync_stamp_and_latest_links() {
    let mut h = H::offline();
    let latest = orma_collectd::model::chain::latest_nodes(&["/d".into()]).unwrap();
    let spec = chain("perception", &["/a", "/b", "/c", "/d"], ChainMode::Lineage);
    h.m.set_flows(vec![spec], latest);
    pipeline(&mut h, 9);
    h.publish(
        300,
        301,
        T0 + 950 * MS,
        0xb0,
        0xb1,
        9999,
        wall(T0 + 949 * MS),
    );
    let w = h.window(T0 + W);
    let c = &w.chains[0];
    assert_eq!(
        (c.name.as_str(), c.mode, c.count),
        ("perception", ChainMode::Lineage, 9)
    );
    let steps: Vec<(u64, u64)> = c
        .steps
        .iter()
        .map(|s| s.as_ref().map(|s| (s.n, s.max_ns)).unwrap())
        .collect();
    assert_eq!(steps, [(9, 2 * MS), (9, 10 * MS), (9, 20 * MS)]);
    assert_eq!(c.e2e.as_ref().unwrap().p50_ns, 20 * MS);
    assert_eq!(c.broken, 1, "a /c that reached no /b");
    let w = h.window(T0 + 2 * W);
    assert_eq!((w.chains[0].count, w.chains[0].e2e.clone()), (0, None));
}

/// Fuse takes the camera's /a and the lidar's /l, both of one stamp, and publishes /out from a
/// timer: the stamp rule cannot tell the inputs apart, a chain can.
#[test]
fn a_publish_with_the_stamp_of_several_inputs_goes_on_with_the_chain_of_each() {
    let mut h = H::offline();
    let spec = |name, from| chain(name, &[from, "/out"], ChainMode::Lineage);
    h.m.set_flows(
        vec![spec("camera", "/a"), spec("lidar", "/l"), spec("x", "/x")],
        Vec::new(),
    );
    for (pid, topic) in [(100, "/a"), (200, "/l")] {
        h.node(pid, 0xa0, "sensor", "/");
        h.publisher(pid, 0xb0, 0xa0, 0xb1, topic);
    }
    h.node(300, 0xa0, "fuse", "/");
    h.subscription(300, 0x10, 0xa0, "/a");
    h.subscription(300, 0x20, 0xa0, "/l");
    h.subscription(300, 0x30, 0xa0, "/x");
    h.publisher(300, 0xb0, 0xa0, 0xb1, "/out");
    for i in 0..3 {
        let t = T0 + i * 100 * MS;
        let ts = i as i64 + 1;
        h.publish(100, 100, t, 0xb0, 0xb1, ts, wall(t));
        // Again with the same stamp: the later one counts.
        h.publish(100, 100, t + 3 * MS, 0xb0, 0xb1, 50 + ts, wall(t));
        h.publish(200, 200, t + 4 * MS, 0xb0, 0xb1, 100 + ts, wall(t));
        h.take(300, 300, t + 2 * MS, 0x11, ts, wall(t));
        h.take(300, 300, t + 5 * MS, 0x11, 50 + ts, wall(t));
        h.take(300, 300, t + 6 * MS, 0x21, 100 + ts, wall(t));
        h.publish(300, 301, t + 10 * MS, 0xb0, 0xb1, 200 + ts, wall(t));
    }
    let w = h.window(T0 + W);
    let got: Vec<_> = w
        .chains
        .iter()
        .map(|c| (c.count, c.broken, c.e2e.as_ref().map(|e| e.max_ns)))
        .collect();
    assert_eq!(
        got,
        [(3, 0, Some(7 * MS)), (3, 0, Some(6 * MS)), (0, 3, None)]
    );
    let stamp = flows(&w, FlowKind::Stamp);
    assert!(stamp.iter().all(|f| (f.count, f.ambiguous) == (0, 3)));
}

/// A flux join (pid 1300) of /a and /b, whose stamps differ, publishing /out. The second set has
/// no frame of /b, though the one of the third is taken already.
#[test]
fn a_joins_publish_comes_from_the_frames_its_callback_was_given() {
    let mut h = H::offline();
    let spec = |name, from| chain(name, &[from, "/out"], ChainMode::Lineage);
    h.m.set_flows(vec![spec("a", "/a"), spec("b", "/b")], Vec::new());
    let endpoint = |h: &mut H, pid: u32, channel: u64, ino: u64, topic: &str, publisher: i32| {
        let signpost = format!("/flux.v6..{}.0123456789abcdef", &topic[1..]);
        let init = orma_ev_flux_channel_init {
            channel,
            dev: 7,
            ino,
            publisher,
            slot_count: 4,
            slot_size: 4096,
            stamp_offset: 0,
        };
        let segment = format!("{signpost}.e0");
        h.ev(
            pid,
            pid,
            INIT,
            ORMA_EV_FLUX_CHANNEL_INIT,
            init,
            &[segment.as_bytes()],
        );
        let ep = orma_ev_flux_endpoint_init {
            endpoint: channel + 0x100,
            fingerprint: 0x0123_4567_89ab_cdef,
            role: 1 - publisher,
            lang: 0,
        };
        let strs = [b"/node".as_slice(), topic.as_bytes(), signpost.as_bytes()];
        h.ev(pid, pid, INIT + 1, ORMA_EV_FLUX_ENDPOINT_INIT, ep, &strs);
    };
    for pid in [1200, 1201, 1300] {
        h.node(pid, 0x1, "node", "/");
    }
    endpoint(&mut h, 1200, 0xa1, 1, "/a", 1);
    endpoint(&mut h, 1201, 0xa1, 2, "/b", 1);
    endpoint(&mut h, 1300, 0xb1, 1, "/a", 0);
    endpoint(&mut h, 1300, 0xb2, 2, "/b", 0);
    endpoint(&mut h, 1300, 0xb3, 3, "/out", 1);
    let commit = |h: &mut H, pid: u32, channel: u64, ticket: u64, at: u64| {
        let t = T0 + at;
        let p = orma_ev_flux_commit {
            channel,
            ticket,
            nbytes: 8,
            stamp: wall(t),
            slot: 0,
            woke: 1,
        };
        h.ev(pid, pid, t, ORMA_EV_FLUX_COMMIT, p, &[]);
    };
    // One visit of the join: the frames it takes, those it gives its callback, and that one's
    // publish 5 ms later.
    let visit = |h: &mut H, ms: u64, takes: &[(u64, u64)], inputs: &[(u64, u64)], out: u64| {
        let t = T0 + ms * MS;
        let p = orma_ev_flux_callback_start {
            executor: 0xee,
            endpoint: 0x1b1,
            entry: 1,
            pad: 0,
        };
        h.ev(1300, 1300, t, ORMA_EV_FLUX_CALLBACK_START, p, &[]);
        for &(channel, ticket) in takes {
            let p = orma_ev_flux_take {
                channel,
                ticket,
                lost: 0,
                stamp: wall(t),
                slot: 0,
                pad: 0,
            };
            h.ev(1300, 1300, t + US, ORMA_EV_FLUX_TAKE, p, &[]);
        }
        for &(channel, ticket) in inputs {
            let p = orma_ev_flux_callback_input { channel, ticket };
            h.ev(1300, 1300, t + 2 * US, ORMA_EV_FLUX_CALLBACK_INPUT, p, &[]);
        }
        if out > 0 {
            commit(h, 1300, 0xb3, out, (ms + 5) * MS);
        }
        let p = orma_ev_flux_callback_end {
            executor: 0xee,
            channel: 0xb1,
            entry: 1,
            delivered: i32::from(out > 0),
        };
        h.ev(
            1300,
            1300,
            t + 6 * MS,
            ORMA_EV_FLUX_CALLBACK_END,
            p,
            &[b"/flux.seg"],
        );
    };
    commit(&mut h, 1200, 0xa1, 1, 0);
    visit(&mut h, 1, &[(0xb1, 1)], &[], 0);
    commit(&mut h, 1201, 0xa1, 1, 10 * MS);
    visit(&mut h, 11, &[(0xb2, 1)], &[(0xb1, 1), (0xb2, 1)], 1);
    commit(&mut h, 1200, 0xa1, 2, 100 * MS);
    commit(&mut h, 1201, 0xa1, 2, 102 * MS);
    visit(&mut h, 103, &[(0xb1, 2), (0xb2, 2)], &[(0xb1, 2)], 2);
    // Traced once the publisher has woken the join, after the take and the callback began.
    commit(&mut h, 1200, 0xa1, 3, 201 * MS + 3 * US);
    visit(&mut h, 201, &[(0xb1, 3)], &[(0xb1, 3), (0xb2, 2)], 3);
    // The take of /b's ticket 9 was lost: its chain breaks instead of going on from another.
    commit(&mut h, 1200, 0xa1, 4, 300 * MS);
    visit(&mut h, 301, &[(0xb1, 4)], &[(0xb1, 4), (0xb2, 9)], 4);
    let w = h.window(T0 + W);
    let got: Vec<_> = w
        .chains
        .iter()
        .map(|c| (c.count, c.broken, c.e2e.as_ref().map(|e| e.max_ns)))
        .collect();
    // /a: 16, 8, 5 and 6 ms. /b: 6 ms, none, 104 ms from the frame that waited, and none.
    assert_eq!(got, [(4, 0, Some(16 * MS)), (2, 2, Some(104 * MS))]);
    let sync: Vec<_> = flows(&w, FlowKind::Sync)
        .iter()
        .map(|f| (f.input.clone(), f.count))
        .collect();
    let id = |t: &str| format!("topic:flux:{t}:0123456789abcdef");
    assert_eq!(sync, [(id("/a"), 4), (id("/b"), 2)]);
    assert!(flows(&w, FlowKind::Blind).is_empty());
}

fn first_mode(h: &mut H) {
    h.node(100, 0xa0, "perception", "/");
    h.publisher(100, 0xb0, 0xa0, 0xb1, "/obstacle");
    h.node(200, 0xa0, "planning", "/");
    h.publisher(200, 0xb0, 0xa0, 0xb1, "/trajectory");
    h.node(300, 0xa0, "control", "/");
    h.publisher(300, 0xb0, 0xa0, 0xb1, "/cmd");
    let mut ts = 0;
    let mut publish = |h: &mut H, pid: u32, ms: u64| {
        ts += 1;
        h.publish(pid, pid, T0 + ms * MS, 0xb0, 0xb1, ts, 0);
    };
    publish(h, 100, 1);
    publish(h, 200, 6);
    publish(h, 300, 9);
    publish(h, 200, 10);
    publish(h, 100, 100);
    publish(h, 300, 101);
    publish(h, 100, 200);
    publish(h, 200, 210);
    publish(h, 300, 230);
}

#[test]
fn first_chains_take_the_next_publish_and_a_restart_breaks_the_run() {
    let mut h = H::offline();
    let spec = chain(
        "react",
        &["/obstacle", "/trajectory", "/cmd"],
        ChainMode::First,
    );
    h.m.set_flows(vec![spec], Vec::new());
    first_mode(&mut h);
    let w = h.window(T0 + W);
    let c = &w.chains[0];
    assert_eq!((c.count, c.broken), (2, 1));
    let s0 = c.steps[0].clone().unwrap();
    assert_eq!((s0.n, s0.max_ns), (2, 10 * MS));
    let e2e = c.e2e.clone().unwrap();
    assert_eq!((e2e.n, e2e.max_ns, e2e.mean_ns), (2, 30 * MS, 19 * MS));
}

fn with_deadline(mut spec: ChainSpec, deadline_ms: u64, constraints_ms: &[i64]) -> ChainSpec {
    spec.deadline = Some(ChainDeadline {
        deadline_ns: deadline_ms * MS,
        constraints_ns: constraints_ms.iter().map(|c| c * MS as i64).collect(),
        overdue: false,
    });
    spec
}

fn overdue(mut spec: ChainSpec) -> ChainSpec {
    spec.deadline.as_mut().unwrap().overdue = true;
    spec
}

/// Per stage the alarms, the overdue ones, the latest start and the on-time ones handled late;
/// then misses, unfinished and unfinished on time.
type Overdue = (Vec<(u64, u64, Option<u64>, u64)>, (u64, u64, u64));

fn overdue_counts(c: &Chain) -> Overdue {
    let e = c.early.as_ref().unwrap();
    let stages = e.stages.iter();
    (
        stages
            .map(|s| (s.alarms, s.overdue, s.worst_ns, s.overdue_on_time))
            .collect(),
        (e.misses, e.unfinished, e.unfinished_on_time),
    )
}

/// The records so far handled up to each millisecond in `from..to`, and the alarms each time.
fn settle_each_ms(h: &mut H, from: u64, to: u64) -> Vec<(u64, ChainAlarm)> {
    h.feed();
    let mut alarms = Vec::new();
    for t in (from..to).step_by(MS as usize) {
        h.m.settle(t, t, t + REAL);
        alarms.extend(h.m.take_alarms().into_iter().map(|a| (t, a)));
    }
    alarms
}

fn stages(c: &Chain) -> Vec<(i64, u64, Option<u64>)> {
    let e = c.early.as_ref().unwrap();
    e.stages
        .iter()
        .map(|s| (s.constraint_ns, s.alarms, s.worst_ns))
        .collect()
}

/// Steps 2, 10, 20 ms: a constraint below zero alarms on each source publish, the start of
/// stage 1 on its constraint is not late, stage 2 is late in all nine instances, and every end
/// is after the deadline. The `/c` that reached no source is not checked.
#[test]
fn lineage_chains_check_each_stage_start_and_the_end() {
    let mut h = H::offline();
    let latest = orma_collectd::model::chain::latest_nodes(&["/d".into()]).unwrap();
    let spec = chain("perception", &["/a", "/b", "/c", "/d"], ChainMode::Lineage);
    h.m.set_flows(vec![with_deadline(spec, 19, &[-1, 2, 9])], latest);
    pipeline(&mut h, 9);
    h.publish(
        300,
        301,
        T0 + 950 * MS,
        0xb0,
        0xb1,
        9999,
        wall(T0 + 949 * MS),
    );
    let w = h.window(T0 + W);
    let c = &w.chains[0];
    assert_eq!(
        stages(c),
        [
            (-(MS as i64), 9, Some(0)),
            (2 * MS as i64, 0, None),
            (9 * MS as i64, 9, Some(10 * MS))
        ]
    );
    assert_eq!(c.early.as_ref().unwrap().misses, 9);
    let w = h.window(T0 + 2 * W);
    assert_eq!(stages(&w.chains[0])[2].1, 0, "counts are per window");
}

/// Sources at 1, 100 and 200 ms; the runs from 1 and 200 end 8 and 30 ms after them, the one
/// from 100 breaks. A constraint below zero alarms on every source publish.
#[test]
fn first_chains_check_each_stage_start_and_the_end() {
    let mut h = H::offline();
    let topics = ["/obstacle", "/trajectory", "/cmd"];
    let react = with_deadline(chain("react", &topics, ChainMode::First), 20, &[0, 7]);
    let tight = with_deadline(chain("tight", &topics, ChainMode::First), 20, &[-1, 30]);
    let plain = chain("plain", &topics, ChainMode::First);
    h.m.set_flows(vec![react, tight, plain], Vec::new());
    first_mode(&mut h);
    let w = h.window(T0 + W);
    assert_eq!(
        stages(&w.chains[0]),
        [(0, 0, None), (7 * MS as i64, 1, Some(10 * MS))]
    );
    assert_eq!(w.chains[0].early.as_ref().unwrap().misses, 1);
    assert_eq!(
        stages(&w.chains[1]),
        [(-(MS as i64), 3, Some(0)), (30 * MS as i64, 0, None)]
    );
    assert_eq!(w.chains[2].early, None);
    assert_eq!((w.chains[0].count, w.chains[0].broken), (2, 1));
}

/// Three messages, the second dropped before `/c`: with `overdue` its stage 2 alarms once, in the
/// first settle past 15 ms, and its deadline counts a miss at 25 ms; without, nothing.
#[test]
fn a_dropped_frame_alarms_once_when_its_constraint_passes() {
    for on in [true, false] {
        let mut h = H::offline();
        let latest = orma_collectd::model::chain::latest_nodes(&["/d".into()]).unwrap();
        let spec = chain("perception", &["/a", "/b", "/c", "/d"], ChainMode::Lineage);
        let spec = with_deadline(spec, 25, &[0, 5, 15]);
        h.m.set_flows(vec![if on { overdue(spec) } else { spec }], latest);
        pipeline_dropping(&mut h, 3, &[1]);
        let alarms = settle_each_ms(&mut h, T0, T0 + 400 * MS);
        let w = h.window(T0 + W);
        let t0 = T0 + 100 * MS;
        if !on {
            assert!(alarms.is_empty(), "{alarms:?}");
            assert_eq!(overdue_counts(&w.chains[0]).1, (0, 0, 0));
            continue;
        }
        let alarm = ChainAlarm {
            chain: "perception".into(),
            stage: 2,
            topic: "/c".into(),
            next_topic: "/d".into(),
            t_source_ns: t0,
            elapsed_ns: 15 * MS + 1,
            constraint_ns: 15 * MS as i64,
            deadline_ns: 25 * MS,
            overdue: true,
        };
        assert_eq!(alarms, [(t0 + 16 * MS, alarm)]);
        let none = (0, 0, None, 0);
        let want = (vec![none, none, (1, 1, None, 0)], (1, 1, 0));
        assert_eq!(overdue_counts(&w.chains[0]), want);
        assert_eq!(w.chains[0].count, 2);
    }
}

/// A run of a `first` chain whose stage 1 starts 8 ms after its source, 3 ms past its constraint,
/// and ends 30 ms after it, 10 ms past the deadline: with `overdue`, one alarm at the constraint
/// and a miss at the deadline, none at the late publishes; without, the alarm at the publish.
#[test]
fn a_late_publish_after_its_overdue_alarm_alarms_no_more() {
    for on in [true, false] {
        let mut h = H::offline();
        let spec = with_deadline(
            chain("c", &["/a", "/b", "/c"], ChainMode::First),
            20,
            &[0, 5],
        );
        h.m.set_flows(vec![if on { overdue(spec) } else { spec }], Vec::new());
        for (pid, topic) in (100..).zip(["/a", "/b", "/c"]) {
            h.node(pid, 0xa0, &topic[1..], "/");
            h.publisher(pid, 0xb0, 0xa0, 0xb1, topic);
        }
        for (pid, ms) in [(100, 0), (101, 8), (102, 30)] {
            h.publish(pid, pid, T0 + ms * MS, 0xb0, 0xb1, 1, 0);
        }
        let alarms = settle_each_ms(&mut h, T0, T0 + 50 * MS);
        let w = h.window(T0 + W);
        let got: Vec<_> = alarms
            .iter()
            .map(|(t, a)| ((t - T0) / MS, a.elapsed_ns, a.overdue))
            .collect();
        let late = Some(8 * MS);
        if on {
            assert_eq!(got, [(6, 5 * MS + 1, true)]);
            let want = (vec![(0, 0, None, 0), (1, 1, late, 0)], (1, 1, 0));
            assert_eq!(overdue_counts(&w.chains[0]), want);
        } else {
            assert_eq!(got, [(8, 8 * MS, false)]);
            let want = (vec![(0, 0, None, 0), (1, 0, late, 0)], (1, 0, 0));
            assert_eq!(overdue_counts(&w.chains[0]), want);
        }
        assert_eq!(w.chains[0].count, 1);
    }
}

/// Stage 1 starts exactly at its constraint and the chain ends exactly at its deadline: neither
/// is overdue, also with a settle at those very times before their records came.
#[test]
fn a_publish_at_the_constraint_is_not_overdue() {
    let mut h = H::offline();
    let spec = with_deadline(
        chain("c", &["/a", "/b", "/c"], ChainMode::First),
        20,
        &[0, 5],
    );
    h.m.set_flows(vec![overdue(spec)], Vec::new());
    for (pid, topic) in (100..).zip(["/a", "/b", "/c"]) {
        h.node(pid, 0xa0, &topic[1..], "/");
        h.publisher(pid, 0xb0, 0xa0, 0xb1, topic);
    }
    h.publish(100, 100, T0, 0xb0, 0xb1, 1, 0);
    h.feed();
    h.m.settle(T0 + 5 * MS, T0, REAL);
    h.publish(101, 101, T0 + 5 * MS, 0xb0, 0xb1, 1, 0);
    h.feed();
    h.m.settle(T0 + 20 * MS, T0, REAL);
    h.publish(102, 102, T0 + 20 * MS, 0xb0, 0xb1, 1, 0);
    let w = h.window(T0 + W);
    assert_eq!(h.m.take_alarms(), []);
    let want = (vec![(0, 0, None, 0), (0, 0, None, 0)], (0, 0, 0));
    assert_eq!(overdue_counts(&w.chains[0]), want);
    assert_eq!(w.chains[0].count, 1);
}

/// `first_mode` with stage 1 due by 7 ms and the end by 20 ms: the run from 100 ms, broken by the
/// source at 200 ms, is overdue and unfinished; the one from 200 ms starts 10 ms and ends 30 ms
/// after its source, so it alarms at 7 ms and misses at 20 ms.
#[test]
fn first_chains_raise_overdue_alarms_for_broken_and_late_runs() {
    let mut h = H::offline();
    let topics = ["/obstacle", "/trajectory", "/cmd"];
    let spec = with_deadline(chain("react", &topics, ChainMode::First), 20, &[0, 7]);
    h.m.set_flows(vec![overdue(spec)], Vec::new());
    first_mode(&mut h);
    let w = h.window(T0 + W);
    let alarms: Vec<_> =
        h.m.take_alarms()
            .iter()
            .map(|a| (a.t_source_ns, a.stage, a.elapsed_ns, a.overdue))
            .collect();
    let at = |ms| T0 + ms * MS;
    let due = 7 * MS + 1;
    assert_eq!(alarms, [(at(100), 1, due, true), (at(200), 1, due, true)]);
    let want = (vec![(0, 0, None, 0), (2, 2, Some(10 * MS), 0)], (2, 2, 0));
    assert_eq!(overdue_counts(&w.chains[0]), want);
    assert_eq!((w.chains[0].count, w.chains[0].broken), (2, 1));
}

/// Records that come after a settle past their constraint: the alarm stands, and the publishes,
/// in time after all, count as on time handled late.
#[test]
fn a_start_recorded_after_its_overdue_alarm_counts_as_on_time() {
    let mut h = H::offline();
    let spec = with_deadline(
        chain("c", &["/a", "/b", "/c"], ChainMode::First),
        20,
        &[0, 5],
    );
    h.m.set_flows(vec![overdue(spec)], Vec::new());
    for (pid, topic) in (100..).zip(["/a", "/b", "/c"]) {
        h.node(pid, 0xa0, &topic[1..], "/");
        h.publisher(pid, 0xb0, 0xa0, 0xb1, topic);
    }
    h.publish(100, 100, T0, 0xb0, 0xb1, 1, 0);
    h.feed();
    h.m.settle(T0 + 30 * MS, T0, REAL);
    h.publish(101, 101, T0 + 3 * MS, 0xb0, 0xb1, 1, 0);
    h.publish(102, 102, T0 + 10 * MS, 0xb0, 0xb1, 1, 0);
    let w = h.window(T0 + W);
    let alarms = h.m.take_alarms();
    assert_eq!(alarms.len(), 1, "{alarms:?}");
    let want = (vec![(0, 0, None, 0), (1, 1, None, 1)], (1, 1, 1));
    assert_eq!(overdue_counts(&w.chains[0]), want);
}

/// A run from 990 ms whose publishes, in time, come only after the window at 1 s closed, as an
/// `LTTng` chunk does, and one from 1.5 s that never starts. By `LTTng` the checks wait a window
/// for the records: no alarm for the first, the second's after the window at 3 s. By preload the
/// first is overdue at the window's close and its start then counts as on time.
#[test]
fn overdue_checks_wait_a_window_for_lttng_records() {
    for method in [Method::Lttng, Method::Preload] {
        let mut h = H::offline();
        h.method = method;
        let spec = with_deadline(
            chain("c", &["/a", "/b", "/c"], ChainMode::First),
            20,
            &[0, 5],
        );
        h.m.set_flows(vec![overdue(spec)], Vec::new());
        for (pid, topic) in (100..).zip(["/a", "/b", "/c"]) {
            h.node(pid, 0xa0, &topic[1..], "/");
            h.publisher(pid, 0xb0, 0xa0, 0xb1, topic);
        }
        let t0 = T0 + W - 10 * MS;
        h.publish(100, 100, t0, 0xb0, 0xb1, 1, 0);
        h.window(T0 + W);
        let early = h.m.take_alarms();
        h.publish(101, 101, t0 + 3 * MS, 0xb0, 0xb1, 1, 0);
        h.publish(102, 102, t0 + 6 * MS, 0xb0, 0xb1, 1, 0);
        h.publish(100, 100, T0 + W + W / 2, 0xb0, 0xb1, 1, 0);
        let w2 = h.window(T0 + 2 * W);
        let at_2 = h.m.take_alarms();
        h.window(T0 + 3 * W);
        let at_3: Vec<_> = h.m.take_alarms().iter().map(|a| a.t_source_ns).collect();
        let on_time = overdue_counts(&w2.chains[0]).0[1].3;
        if method == Method::Lttng {
            assert_eq!((early.len(), at_2.len(), on_time), (0, 0, 0));
        } else {
            assert_eq!((early.len(), at_2.len(), on_time), (1, 1, 1));
        }
        assert_eq!(
            at_3,
            if method == Method::Lttng {
                vec![T0 + W + W / 2]
            } else {
                vec![]
            }
        );
        assert_eq!(w2.chains[0].count, 1);
    }
}

#[test]
fn an_overdue_chain_keeps_to_64_topics() {
    let names: Vec<String> = (0..65).map(|i| format!("/t{i}")).collect();
    let topics: Vec<&str> = names.iter().map(String::as_str).collect();
    let spec = with_deadline(chain("long", &topics, ChainMode::Lineage), 10, &[1; 64]);
    assert!(orma_collectd::model::chain::check(std::slice::from_ref(&spec)).is_ok());
    let err = orma_collectd::model::chain::check(&[overdue(spec)]).unwrap_err();
    assert_eq!(err, "chain \"long\" with overdue has more than 64 topics");
    let fits = with_deadline(
        chain("fits", &topics[..64], ChainMode::Lineage),
        10,
        &[1; 63],
    );
    assert!(orma_collectd::model::chain::check(&[overdue(fits)]).is_ok());
}

/// Records handled every millisecond, as orma-collectd does for a reader of alarms, give the window
/// and the alarms that handling them at the window's end gives; the alarm of a publish is there
/// once the records up to it are handled.
#[test]
fn records_handled_in_steps_give_the_same_window_and_alarms() {
    let run = |step: Option<u64>| {
        let mut h = H::offline();
        let latest = orma_collectd::model::chain::latest_nodes(&["/d".into()]).unwrap();
        let topics = ["/a", "/b", "/c", "/d"];
        let spec = chain("perception", &topics, ChainMode::Lineage);
        let first = with_deadline(chain("react", &topics, ChainMode::First), 19, &[0, 1, 30]);
        h.m.set_flows(vec![with_deadline(spec, 19, &[-1, 2, 9]), first], latest);
        pipeline(&mut h, 9);
        h.feed();
        let mut alarms = Vec::new();
        for t in (T0..T0 + W).step_by(step.unwrap_or(W) as usize) {
            if step.is_some() {
                h.m.settle(t, t, t + REAL);
                let new = h.m.take_alarms();
                for a in &new {
                    assert_eq!((a.t_source_ns + a.elapsed_ns).div_ceil(MS) * MS, t, "{a:?}");
                }
                alarms.extend(new);
            }
        }
        let mut windows = [h.window(T0 + W), h.window(T0 + 2 * W)];
        alarms.extend(h.m.take_alarms());
        for w in &mut windows {
            w.agent.collect_ns = 0;
        }
        (windows, h.m.take_samples(), alarms)
    };
    let (whole, stepped) = (run(None), run(Some(MS)));
    assert_eq!(whole.0, stepped.0);
    assert_eq!(whole.1, stepped.1);
    assert_eq!(whole.2, stepped.2);
    // Per source publish: stages 0 and 2 of the first chain, stage 1 of the second.
    let stages: Vec<_> = stepped
        .2
        .iter()
        .map(|a| (a.chain.as_str(), a.stage))
        .collect();
    let each = [("perception", 0), ("react", 1), ("perception", 2)];
    assert_eq!(stages, each.repeat(9));
    assert_eq!(
        stepped.2[2],
        ChainAlarm {
            chain: "perception".into(),
            stage: 2,
            topic: "/c".into(),
            next_topic: "/d".into(),
            t_source_ns: T0,
            elapsed_ns: 10 * MS,
            constraint_ns: 9 * MS as i64,
            deadline_ns: 19 * MS,
            overdue: false,
        }
    );
}

/// The verdicts of `early_miss.json`, which the CLI's own test holds `orma deadline eval`
/// to as well: one instance per window, its first alarm and whether it missed. A missing step
/// was not published. A case without `overdue` gives the same with it.
#[test]
fn live_alarms_agree_with_the_offline_evaluation() {
    let cases: serde_json::Value = serde_json::from_str(include_str!("early_miss.json")).unwrap();
    let int = |v: &serde_json::Value| v.as_i64().unwrap();
    for case in cases.as_array().unwrap() {
        let given = case["overdue"].as_bool().unwrap_or(false);
        for overdue in [given, true] {
            let topics = ["/t0", "/t1", "/t2", "/t3", "/t4"];
            let mut spec = chain("c", &topics, ChainMode::First);
            spec.deadline = Some(ChainDeadline {
                deadline_ns: case["deadline_ns"].as_u64().unwrap(),
                constraints_ns: case["constraints_ns"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(int)
                    .collect(),
                overdue,
            });
            let mut h = H::offline();
            h.m.set_flows(vec![spec], Vec::new());
            for (pid, topic) in (100..).zip(topics) {
                h.node(pid, 0xa0, &topic[1..], "/");
                h.publisher(pid, 0xb0, 0xa0, 0xb1, topic);
            }
            for (i, instance) in (0..).zip(case["instances"].as_array().unwrap()) {
                let t0 = T0 + i * W;
                let steps = instance["steps_ns"].as_array().unwrap();
                let starts =
                    std::iter::once(Some(0)).chain(steps.iter().map(serde_json::Value::as_u64));
                for (pid, at) in (100..).zip(starts) {
                    if let Some(at) = at {
                        h.publish(pid, pid, t0 + at, 0xb0, 0xb1, t0.cast_signed(), 0);
                    }
                }
                let w = h.window(t0 + W);
                let first = stages(&w.chains[0]).iter().position(|s| s.1 > 0);
                let want = instance["first_alarm"]
                    .as_u64()
                    .map(|k| usize::try_from(k).unwrap());
                assert_eq!(first, want, "{instance}");
                let e = w.chains[0].early.as_ref().unwrap();
                let miss = u64::from(instance["miss"].as_bool().unwrap());
                assert_eq!(e.misses, miss, "{instance}");
                // Records in time order: every miss is counted when the deadline passes.
                assert_eq!(e.unfinished, if overdue { miss } else { 0 }, "{instance}");
            }
        }
    }
}

#[test]
fn a_deadline_needs_a_constraint_per_stage() {
    let spec = chain("p", &["/a", "/b", "/c"], ChainMode::Lineage);
    let err = orma_collectd::model::chain::check(&[with_deadline(spec.clone(), 10, &[1])]);
    assert_eq!(
        err.unwrap_err(),
        "chain \"p\" has 2 stages but 1 constraints"
    );
    assert!(orma_collectd::model::chain::check(&[with_deadline(spec, 10, &[1, 2])]).is_ok());
}

#[test]
fn analyze_writes_chain_steps_from_the_meta_or_the_argument() {
    let dir = scratch("chains");
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../common/orma_proto/golden/meta/meta.json");
    let mut meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(golden).unwrap()).unwrap();
    meta["ros"] = serde_json::json!([]);
    meta["started"] = serde_json::json!({"mono_ns": T0, "real_ns": T0 + REAL});
    meta["methods_by_pid"] = [100, 200, 300]
        .into_iter()
        .map(|p| (p.to_string(), serde_json::json!("preload")))
        .collect();
    meta["options"]["chains"] = serde_json::json!([{"name": "react", "topics": ["/obstacle", "/trajectory", "/cmd"], "mode": "first"}]);
    std::fs::write(dir.join("meta.json"), meta.to_string()).unwrap();
    let line = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../common/orma_proto/golden/window_line/line.json");
    let line: serde_json::Value = serde_json::from_slice(&std::fs::read(line).unwrap()).unwrap();
    std::fs::write(dir.join("windows.jsonl"), format!("{line}\n")).unwrap();
    let mut h = H::offline();
    first_mode(&mut h);
    h.span(100, 100, T0 + 300 * MS, 1, "fit");
    h.span_end(100, 100, T0 + 304 * MS, 1);
    let header = orma_evfile_header {
        magic: ORMA_EVFILE_MAGIC,
        version: orma_common::shm::ORMA_SHM_VERSION,
        pad: 0,
    };
    let mut file = orma_common::bytes_of(&header).to_vec();
    file.extend_from_slice(&h.batch);
    std::fs::write(dir.join("events/000.ormaev"), file).unwrap();

    let report = orma_collectd::analyze::run(&dir, Vec::new(), &View::default()).unwrap();
    let rows = std::fs::read_to_string(dir.join("analysis/chains.csv")).unwrap();
    let rows: Vec<&str> = rows.lines().collect();
    assert_eq!(rows[0], "chain,mode,step,topic,t_source_ns,latency_ns");
    // Each source publish has a row of step 0, the broken run's at 100 ms too.
    let source = |at| format!("react,first,0,topic:ros:/obstacle,{at},0");
    assert_eq!(
        rows[1..],
        [
            source(T0 + MS),
            format!("react,first,1,topic:ros:/trajectory,{},{}", T0 + MS, 5 * MS),
            format!("react,first,2,topic:ros:/cmd,{},{}", T0 + MS, 8 * MS),
            source(T0 + 100 * MS),
            source(T0 + 200 * MS),
            format!(
                "react,first,1,topic:ros:/trajectory,{},{}",
                T0 + 200 * MS,
                10 * MS
            ),
            format!("react,first,2,topic:ros:/cmd,{},{}", T0 + 200 * MS, 30 * MS),
        ]
    );
    assert!(
        report.text.contains("         2          1  react"),
        "{}",
        report.text
    );
    assert!(report.text.contains("span duration"), "{}", report.text);
    let summary = std::fs::read_to_string(dir.join("analysis/summary.csv")).unwrap();
    assert!(
        summary.lines().any(|l| l.starts_with("chain step")
            && l.ends_with(",2,8000000,30000000,30000000,30000000,30000000,")),
        "{summary}"
    );

    let only = orma_collectd::analyze::parse_chain("plan=/trajectory,/cmd:first").unwrap();
    orma_collectd::analyze::run(&dir, vec![only], &View::default()).unwrap();
    let rows = std::fs::read_to_string(dir.join("analysis/chains.csv")).unwrap();
    assert!(
        rows.lines()
            .skip(1)
            .all(|l| l.starts_with("plan,first,0,") || l.starts_with("plan,first,1,")),
        "{rows}"
    );
    assert_eq!(rows.lines().count(), 1 + 3 + 3);
    assert!(orma_collectd::analyze::parse_chain("one=/a").is_err());
    let inside = orma_collectd::analyze::parse_chain("x=/a,/b:first,/c").unwrap_err();
    assert!(inside.contains("after the last topic"), "{inside}");
    assert_eq!(
        orma_collectd::analyze::parse_chain("p=/a,/b").unwrap().mode,
        ChainMode::Lineage
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Writes the recording of `h`'s records into `dir`, with `snap` as its one window.
fn write_recording(dir: &std::path::Path, h: &H, pids: &[u32], snap: &Window) {
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../common/orma_proto/golden");
    let read = |name: &str| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(golden.join(name)).unwrap()).unwrap()
    };
    let mut meta = read("meta/meta.json");
    meta["ros"] = serde_json::json!([]);
    meta["started"] = serde_json::json!({"mono_ns": T0, "real_ns": T0 + REAL});
    meta["methods_by_pid"] = pids
        .iter()
        .map(|p| (p.to_string(), serde_json::json!("preload")))
        .collect();
    std::fs::write(dir.join("meta.json"), meta.to_string()).unwrap();
    let mut line = read("window_line/line.json");
    line["snap"] = serde_json::to_value(snap).unwrap();
    std::fs::write(dir.join("windows.jsonl"), format!("{line}\n")).unwrap();
    let header = orma_evfile_header {
        magic: ORMA_EVFILE_MAGIC,
        version: orma_common::shm::ORMA_SHM_VERSION,
        pad: 0,
    };
    let mut file = orma_common::bytes_of(&header).to_vec();
    file.extend_from_slice(&h.batch);
    std::fs::write(dir.join("events/000.ormaev"), file).unwrap();
}

/// The window of `h`'s records as orma-collectd writes it, with the processes' starttimes.
fn live_window(h: &H, pids: &[u32]) -> Window {
    let mut live = H::offline();
    for &pid in pids {
        live.m.set_starttime(pid, 7000 + u64::from(pid));
    }
    live.batch.clone_from(&h.batch);
    live.window(T0 + W)
}

#[test]
fn analyze_names_each_callback_by_its_id_in_the_windows() {
    let dir = scratch("names");
    let pids = [100, 200, 300, 400];
    let mut h = H::offline();
    fan_out(&mut h, 10);
    let snap = live_window(&h, &pids);
    write_recording(&dir, &h, &pids, &snap);
    let report = orma_collectd::analyze::run(&dir, Vec::new(), &View::default()).unwrap();

    let rows = std::fs::read_to_string(dir.join("analysis/callbacks.csv")).unwrap();
    let mut rows = rows.lines().map(|l| l.split(',').collect::<Vec<_>>());
    assert_eq!(rows.next().unwrap().last(), Some(&"name"));
    let mut seen = 0;
    for r in rows {
        let c = snap.callbacks.iter().find(|c| c.id == r[0]);
        let c = c.unwrap_or_else(|| panic!("{} is in no window", r[0]));
        assert_eq!(c.node.as_deref(), Some(r[1]));
        assert_eq!(r.last(), Some(&"/listener sub /chatter"));
        seen += 1;
    }
    assert_eq!(seen, 30);
    let id = &snap
        .callbacks
        .iter()
        .find(|c| c.id.contains(":200:"))
        .unwrap()
        .id;
    let named = format!("/listener sub /chatter  {id}");
    assert!(report.text.contains(&named), "{}", report.text);
    let summary = std::fs::read_to_string(dir.join("analysis/summary.csv")).unwrap();
    assert!(
        summary
            .lines()
            .any(|l| l.starts_with(&format!("callback duration,{id},"))
                && l.ends_with(",/listener sub /chatter")),
        "{summary}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// D publishes twice from its latest input: the second publish is an older message's age, not
/// how long the source's publish took to reach `/d`.
#[test]
fn analyze_tells_the_first_output_of_a_source_from_the_later_ones() {
    let dir = scratch("first_output");
    let pids = [100, 200, 300, 400];
    let mut h = H::offline();
    pipeline(&mut h, 1);
    let again = T0 + 60 * MS;
    h.publish(400, 401, again, 0xb0, 0xb1, 5000, wall(again));
    let snap = live_window(&h, &pids);
    write_recording(&dir, &h, &pids, &snap);
    let meta = dir.join("meta.json");
    let mut m: serde_json::Value = serde_json::from_slice(&std::fs::read(&meta).unwrap()).unwrap();
    m["options"]["latest_nodes"] = serde_json::json!(["/d"]);
    std::fs::write(&meta, m.to_string()).unwrap();
    let spec = chain("p", &["/a", "/b", "/c", "/d"], ChainMode::Lineage);
    orma_collectd::analyze::run(&dir, vec![spec], &View::default()).unwrap();
    let summary = std::fs::read_to_string(dir.join("analysis/summary.csv")).unwrap();
    let rows = |table: &str| -> Vec<Vec<&str>> {
        summary
            .lines()
            .filter(|l| l.starts_with(table))
            .map(|l| l.split(',').collect())
            .collect()
    };
    let steps = rows("chain step");
    let last = steps.iter().find(|r| r[1] == "p:3:topic:ros:/d").unwrap();
    assert_eq!((last[2], last[7]), ("2", "60000000"));
    // Only the step where a source has several outputs: the others would repeat the table above.
    let first = rows("chain first output");
    assert_eq!(first.len(), 1, "{summary}");
    assert_eq!(
        (first[0][1], first[0][2], first[0][7]),
        ("p:3:topic:ros:/d", "1", "20000000")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn analyze_shows_the_chosen_sections_and_nodes_as_text_or_json() {
    let dir = scratch("view");
    let pids = [100, 200, 300, 400];
    let mut h = H::offline();
    pipeline(&mut h, 3);
    let snap = live_window(&h, &pids);
    write_recording(&dir, &h, &pids, &snap);
    let run = |view: &View| {
        let spec = chain("p", &["/a", "/b"], ChainMode::Lineage);
        orma_collectd::analyze::run(&dir, vec![spec], view)
            .unwrap()
            .text
    };
    let mut view = View::default();
    view.set_only("chains,callbacks").unwrap();
    view.set_node("/b").unwrap();
    let text = run(&view);
    assert!(
        text.contains("/b sub /a") && text.contains("p:1:topic:ros:/b"),
        "{text}"
    );
    assert!(
        !text.contains("/d timer") && !text.contains("transport hop"),
        "{text}"
    );
    let summary = std::fs::read_to_string(dir.join("analysis/summary.csv")).unwrap();
    assert!(
        summary.contains("/d timer") && summary.contains("transport hop"),
        "{summary}"
    );

    view.json = true;
    let v: serde_json::Value = serde_json::from_str(&run(&view)).unwrap();
    let rows = v["latency"].as_array().unwrap();
    let row = |table: &str| rows.iter().find(|r| r["table"] == table).unwrap();
    let c = row("callback duration");
    assert_eq!(
        (&c["name"], &c["node"]),
        (&"/b sub /a".into(), &"/b".into())
    );
    assert_eq!((&c["n"], &c["max_ns"]), (&3.into(), &(2 * MS - US).into()));
    assert_eq!(row("chain step")["max_ns"], 2 * MS);
    assert_eq!(v["chains"][0]["complete"], 3);
    assert!(
        v.get("subscriptions").is_none() && v.get("nodes").is_none(),
        "{v}"
    );

    let all: serde_json::Value = serde_json::from_str(&run(&View {
        json: true,
        ..View::default()
    }))
    .unwrap();
    assert_eq!(
        all["latency"].as_array().unwrap().len(),
        summary.lines().count() - 1
    );
    // A subscription and a flow name their node inside their id.
    let mut c = View::default();
    c.set_node("/c").unwrap();
    c.json = true;
    let of_c: serde_json::Value = serde_json::from_str(&run(&c)).unwrap();
    for part in ["subscriptions", "flows", "nodes"] {
        let rows = of_c[part].as_array().unwrap();
        assert!(
            !rows.is_empty() && rows.iter().all(|r| r["node"] == "/c"),
            "{part}: {rows:?}"
        );
    }

    assert!(
        view.set_only("chain")
            .unwrap_err()
            .contains("not one of transport,")
    );
    view.set_node("/nope").unwrap();
    let e = orma_collectd::analyze::run(&dir, Vec::new(), &view)
        .err()
        .unwrap();
    assert!(e.ends_with("no such node"), "{e}");
    std::fs::remove_dir_all(&dir).unwrap();
}

fn edit_meta(dir: &std::path::Path, edit: impl Fn(&mut serde_json::Value)) {
    let path = dir.join("meta.json");
    let mut m = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    edit(&mut m);
    std::fs::write(&path, m.to_string()).unwrap();
}

#[test]
fn analyze_json_splits_a_chain_row_into_chain_step_and_topic() {
    let dir = scratch("chain_fields");
    let mut h = H::offline();
    pipeline(&mut h, 3);
    let pids = [100, 200, 300, 400];
    write_recording(&dir, &h, &pids, &live_window(&h, &pids));
    // A name with the separator of the id in it.
    let spec = chain("p:x", &["/a", "/b", "/c"], ChainMode::Lineage);
    let view = View {
        json: true,
        ..View::default()
    };
    let text = orma_collectd::analyze::run(&dir, vec![spec], &view)
        .unwrap()
        .text;
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let rows = v["latency"].as_array().unwrap();
    let step = |k: usize| {
        let id = format!("p:x:{k}:topic:ros:/{}", ["a", "b", "c"][k]);
        rows.iter().find(|r| r["entity"] == id).unwrap()
    };
    for (k, topic) in [(1, "/b"), (2, "/c")] {
        let r = step(k);
        assert_eq!(
            (&r["chain"], &r["step"], &r["topic"]),
            (&"p:x".into(), &k.into(), &topic.into())
        );
        assert_eq!((&r["table"], &r["n"]), (&"chain step".into(), &3.into()));
    }
    let others = rows.iter().filter(|r| r["table"] != "chain step");
    assert!(others.clone().count() > 0 && others.into_iter().all(|r| r.get("chain").is_none()));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// D's timer publishes from its latest `/c`: linked only by naming D, in the recording or later.
#[test]
fn analyze_links_the_latest_nodes_it_is_given() {
    let dir = scratch("latest_nodes");
    let mut h = H::offline();
    pipeline(&mut h, 3);
    let pids = [100, 200, 300, 400];
    write_recording(&dir, &h, &pids, &live_window(&h, &pids));
    let complete = |nodes: &[&str]| {
        let spec = chain("p", &["/a", "/b", "/c", "/d"], ChainMode::Lineage);
        let mut view = View {
            json: true,
            summary: true,
            ..View::default()
        };
        view.latest_nodes = nodes.iter().map(|n| (*n).to_string()).collect();
        let r = orma_collectd::analyze::run(&dir, vec![spec], &view)?;
        let v: serde_json::Value = serde_json::from_str(&r.text).unwrap();
        Ok::<_, String>(v["chains"][0]["complete"].as_u64())
    };
    assert_eq!(complete(&[]), Ok(Some(0)));
    assert_eq!(complete(&["/d"]), Ok(Some(3)));
    assert!(complete(&["("]).is_err());
    assert!(complete(&["d"]).unwrap_err().contains("no whole node name"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// D publishes twice from its latest input, one step is never published, and nothing says what
/// was lost: the first output's time, a 0 with no times, and null.
#[test]
fn analyze_summary_tells_a_zero_from_a_value_it_does_not_have() {
    let dir = scratch("summary");
    let pids = [100, 200, 300, 400];
    let mut h = H::offline();
    pipeline(&mut h, 1);
    let again = T0 + 60 * MS;
    h.publish(400, 401, again, 0xb0, 0xb1, 5000, wall(again));
    let mut snap = live_window(&h, &pids);
    // One thread for two nodes.
    let ids = snap
        .nodes
        .iter()
        .filter(|n| ["/b", "/c"].contains(&&*n.fqn));
    let nodes: Vec<String> = ids.map(|n| n.id.clone()).collect();
    snap.executors = vec![Executor {
        id: "e:200:1:x".into(),
        kind: ExecutorKind::Rclcpp,
        nodes,
        groups: Vec::new(),
        callbacks: Vec::new(),
        busy_pct: None,
        oncpu_pct: None,
        wait: None,
        dispatch: None,
    }];
    snap.threads = vec![Thread {
        id: "t:200:1:201".into(),
        tid: 201,
        name: "b".into(),
        policy: "other".into(),
        prio: 0,
        cpu_pct: Some(12.5),
        in_callback_cpu_pct: None,
        cpu_wait: None,
        futex: None,
        bucket: "executor:e:200:1:x".into(),
        cpus: vec![0],
    }];
    write_recording(&dir, &h, &pids, &snap);
    edit_meta(&dir, |m| {
        m["options"]["latest_nodes"] = serde_json::json!(["/d"]);
        m["options"]["loss"] = true.into();
        m["options"]["gpu"] = false.into();
        m["state"] = "finalized".into();
        m["gaps"] = serde_json::json!([]);
        m["ended"] = serde_json::json!({"mono_ns": T0 + 10_000 * MS, "real_ns": 1});
        m["interference"]["threads"] = serde_json::json!([{
            "pid": 200, "tid": 201, "comm": "b", "minflt": 0, "majflt": 0, "slices": 1,
            "run_ns": 3_000 * MS, "wait_ns": 550 * MS,
        }]);
        m["counts"] = serde_json::json!({"p:100:1": {"events": 9, "lost": 4}});
        m["drops"] = serde_json::json!({"shm_ring": 4, "ormad_ring": 0, "lttng": 0});
        m["probes_missing"] = [100, 200]
            .map(|pid| {
                serde_json::json!({
                    "pid": pid, "method": "preload", "point": "rmw_take", "reason": "not seen",
                })
            })
            .to_vec()
            .into();
    });
    let run = |json, chains| {
        let view = View {
            json,
            summary: true,
            ..View::default()
        };
        orma_collectd::analyze::run(&dir, chains, &view)
            .unwrap()
            .text
    };
    let specs = || {
        vec![
            chain("p", &["/a", "/b", "/c", "/d"], ChainMode::Lineage),
            chain("q", &["/a", "/never"], ChainMode::Lineage),
        ]
    };
    let v: serde_json::Value = serde_json::from_str(&run(true, specs())).unwrap();
    let last = &v["chains"][0]["steps"][2];
    assert_eq!(
        (&last["step"], &last["topic"], &last["n"], &last["outputs"]),
        (&3.into(), &"/d".into(), &1.into(), &2.into())
    );
    assert_eq!(last["max_ns"], 20 * MS);
    let never = &v["chains"][1];
    assert_eq!(
        (&never["published"], &never["complete"], &never["broken"]),
        (&1.into(), &0.into(), &0.into())
    );
    let step = &never["steps"][0];
    assert_eq!((&step["topic"], &step["n"]), (&"/never".into(), &0.into()));
    assert!(step["p50_ns"].is_null() && step["max_ns"].is_null(), "{v}");

    let slowest = v["callbacks"]["slowest_by_p99"].as_array().unwrap();
    let p99: Vec<u64> = slowest
        .iter()
        .map(|r| r["p99_ns"].as_u64().unwrap())
        .collect();
    assert!(!p99.is_empty() && p99.is_sorted_by(|a, b| a >= b), "{v}");
    let m = &v["measurement"];
    assert_eq!(
        (&m["events_lost"]["total"], &m["events_lost"]["shm_ring"]),
        (&4.into(), &4.into())
    );
    let off = m["options_off"].as_array().unwrap();
    assert!(
        off.contains(&"gpu".into()) && !off.contains(&"loss".into()),
        "{m}"
    );
    let c = &v["cpu"];
    let thread = &c["busiest_threads"][0];
    assert_eq!(
        (&thread["tid"], &thread["run_pct"], &thread["wait_pct"]),
        (&201.into(), &30.0.into(), &5.5.into())
    );
    assert_eq!(thread["nodes"], serde_json::json!(["/b", "/c"]));
    assert_eq!(thread["cpus"], serde_json::json!([0]));
    // One run in 10 s: 2 ms less the time to its start.
    let b = slowest.iter().find(|r| r["name"] == "/b sub /a").unwrap();
    assert_eq!((&b["hz"], &b["busy_pct"]), (&0.1.into(), &0.0.into()));
    assert_eq!(m["duration_s"], 10.0);
    let missing = m["not_measured"].as_array().unwrap();
    let probe = missing.iter().find(|r| r["item"] == "rmw_take").unwrap();
    assert_eq!((&probe["n"], &probe["processes"]), (&2.into(), &2.into()));
    for item in ["chains", "callbacks", "events_lost"] {
        assert!(missing.iter().all(|r| r["item"] != item), "{item}: {m}");
    }

    let text = run(false, specs());
    assert!(
        text.contains("chain p (lineage) from /a: 1 published, 2 complete")
            && text.contains("4 lost")
            && text.contains("not measured: rmw_take (2): not seen"),
        "{text}"
    );

    edit_meta(&dir, |m| {
        m["state"] = "truncated".into();
        m["options"]["chains"] = serde_json::Value::Null;
        m["interference"]["threads"] = serde_json::json!([]);
    });
    let v: serde_json::Value = serde_json::from_str(&run(true, Vec::new())).unwrap();
    let missing = v["measurement"]["not_measured"].as_array().unwrap();
    // Without the kernel's counters the windows still have the thread's CPU, but not its wait.
    let thread = &v["cpu"]["busiest_threads"][0];
    assert_eq!(
        (&thread["run_pct"], &thread["tid"]),
        (&12.5.into(), &201.into())
    );
    assert!(thread["wait_pct"].is_null(), "{v}");
    for item in ["chains", "events_lost", "threads' wait_pct"] {
        assert!(missing.iter().any(|r| r["item"] == item), "{item}: {v}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A window without a loss count is not a loss of 0, and a subscription without any is named.
#[test]
fn analyze_summary_counts_the_subscriptions_without_a_loss_count() {
    let dir = scratch("summary_loss");
    let pids = [100, 200, 300, 400];
    let mut h = H::offline();
    pipeline(&mut h, 3);
    write_recording(&dir, &h, &pids, &live_window(&h, &pids));
    let view = View {
        json: true,
        summary: true,
        ..View::default()
    };
    let text = orma_collectd::analyze::run(&dir, Vec::new(), &view)
        .unwrap()
        .text;
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let l = &v["subscription_loss"];
    let count = |k: &str| l[k].as_u64().unwrap();
    let missing = v["measurement"]["not_measured"].as_array().unwrap();
    let named = missing.iter().find(|r| r["item"] == "subscription loss");
    let unknown = count("subscriptions") - count("measured");
    assert!(unknown > 0 && count("measured") > 0, "{v}");
    assert_eq!(named.unwrap()["n"], unknown, "{v}");
    assert_eq!(l["lost"], 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A recording that nothing was observed in has an event file with only its header.
#[test]
fn analyze_says_that_a_recording_has_no_events() {
    let dir = scratch("no_events");
    let h = H::offline();
    write_recording(&dir, &h, &[100], &live_window(&h, &[100]));
    let e = orma_collectd::analyze::run(&dir, Vec::new(), &View::default())
        .err()
        .unwrap();
    assert!(e.contains("no events"), "{e}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn analyze_finds_the_recording_in_the_directory_given_to_record() {
    use orma_collectd::analyze::recording_dir;
    let out = scratch("parent");
    let err = recording_dir(&out).unwrap_err();
    assert!(err.ends_with("no recording in this directory"), "{err}");
    let one = out.join("orma-1");
    std::fs::create_dir(&one).unwrap();
    std::fs::write(one.join("meta.json"), "{}").unwrap();
    assert_eq!(recording_dir(&out).unwrap(), one);
    assert_eq!(recording_dir(&one).unwrap(), one);
    let two = out.join("orma-2");
    std::fs::create_dir(&two).unwrap();
    std::fs::write(two.join("meta.json"), "{}").unwrap();
    let err = recording_dir(&out).unwrap_err();
    let list = format!("\n  {}\n  {}", one.display(), two.display());
    assert!(err.ends_with(&list), "{err}");
    std::fs::remove_dir_all(&out).unwrap();
}

#[test]
fn analyze_times_cuda_futex_and_dds_per_run_with_the_host_around_the_tail() {
    let dir = scratch("calls");
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../common/orma_proto/golden/meta/meta.json");
    let mut meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(golden).unwrap()).unwrap();
    meta["ros"] = serde_json::json!([]);
    meta["started"] = serde_json::json!({"mono_ns": T0, "real_ns": T0 + REAL});
    meta["methods_by_pid"] = [100, 700]
        .into_iter()
        .map(|p| (p.to_string(), serde_json::json!("preload")))
        .collect();
    meta["options"]["gpu"] = serde_json::json!(true);
    meta["options"]["futex"] = serde_json::json!(true);
    std::fs::write(dir.join("meta.json"), meta.to_string()).unwrap();
    let line = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../common/orma_proto/golden/window_line/line.json");
    let line: serde_json::Value = serde_json::from_slice(&std::fs::read(line).unwrap()).unwrap();
    let mut lines = String::new();
    for (i, (core, hot)) in [(0, 40.0), (3, 91.5)].into_iter().enumerate() {
        let mut l = line.clone();
        l["t_mono_ns"] = serde_json::json!(T0 + (i as u64 + 1) * W);
        l["snap"]["threads"][0]["tid"] = serde_json::json!(700);
        l["snap"]["threads"][0]["cpus"] = serde_json::json!([1, 3]);
        l["snap"]["host"]["throttle"]["core"] = serde_json::json!(core);
        l["snap"]["host"]["thermal"][1]["temp_c"] = serde_json::json!(hot);
        lines.push_str(&format!("{l}\n"));
    }
    std::fs::write(dir.join("windows.jsonl"), lines).unwrap();

    let mut h = H::offline();
    h.node(700, 0xa0, "infer", "/");
    h.timer(700, 0x50, 100 * MS as i64, 0xa0, 0x51);
    for i in 0..15 {
        let t = T0 + i * 100 * MS;
        let sync = if i == 12 { 9 * MS } else { MS };
        h.start(700, 700, t, 0x51, false);
        h.cuda(700, 700, t + MS, ORMA_CUDA_LAUNCH, 10 * US, 0, 0);
        h.cuda(
            700,
            700,
            t + 2 * MS + sync,
            ORMA_CUDA_SYNC_STREAM,
            sync,
            0,
            0,
        );
        h.futex(700, 700, t + 15 * MS, 2 * MS);
        h.end(700, 700, t + 20 * MS, 0x51);
    }
    h.node(100, 0xa1, "talker", "/");
    h.publisher(100, 0xb0, 0xa1, 0xb1, "/chatter");
    let p = orma_ev_publish {
        publisher: 0xb0,
        message: 1,
        stamp: 0,
    };
    let t = T0 + 5 * MS;
    h.ev(100, 100, t, ORMA_EV_RCLCPP_PUBLISH, p, &[]);
    h.ev(100, 100, t + 10 * US, ORMA_EV_RCL_PUBLISH, p, &[]);
    h.dds_write(100, 100, t + 40 * US, 15 * US);
    let r = orma_ev_rmw_publish {
        rmw_publisher: 0xb1,
        message: 1,
        timestamp: 1,
        stamp: 0,
    };
    h.ev(100, 100, t + 45 * US, ORMA_EV_RMW_PUBLISH, r, &[]);
    h.rmw_call(
        100,
        t + 50 * US,
        0xb1,
        42 * US,
        ORMA_RMW_CALL_PUBLISH,
        false,
    );
    let header = orma_evfile_header {
        magic: ORMA_EVFILE_MAGIC,
        version: orma_common::shm::ORMA_SHM_VERSION,
        pad: 0,
    };
    let mut file = orma_common::bytes_of(&header).to_vec();
    file.extend_from_slice(&h.batch);
    std::fs::write(dir.join("events/000.ormaev"), file).unwrap();

    let report = orma_collectd::analyze::run(&dir, Vec::new(), &View::default()).unwrap();
    let callbacks = std::fs::read_to_string(dir.join("analysis/callbacks.csv")).unwrap();
    let rows: Vec<&str> = callbacks.lines().collect();
    assert!(
        rows[0].ends_with(",cuda_ns,cuda_sync_ns,futex_ns,name"),
        "{}",
        rows[0]
    );
    assert_eq!(rows.len(), 1 + 15);
    assert!(
        rows[1].ends_with(&format!(",{},{},{},", 10 * US + MS, MS, 2 * MS)),
        "{}",
        rows[1]
    );
    let publishes = std::fs::read_to_string(dir.join("analysis/publishes.csv")).unwrap();
    assert_eq!(
        publishes.lines().nth(1).unwrap(),
        format!("topic:ros:/chatter,100,100,{},25000,15000", t + 40 * US)
    );
    let rmw = std::fs::read_to_string(dir.join("analysis/rmw_calls.csv")).unwrap();
    assert_eq!(
        rmw.lines().nth(1).unwrap(),
        format!("topic:ros:/chatter,,100,100,{},publish,42000", t + 50 * US)
    );
    let tails = std::fs::read_to_string(dir.join("analysis/tails.csv")).unwrap();
    let worst = tails
        .lines()
        .find(|l| l.starts_with("callback CUDA synchronize,") && l.contains(",1,"))
        .unwrap();
    let f: Vec<&str> = worst.split(',').collect();
    assert_eq!(
        f[3..],
        [
            &(9 * MS).to_string()[..],
            &(T0 + 1200 * MS).to_string(),
            "2385",
            "91.5",
            "3",
            "210",
            "36.0",
            "idle"
        ]
    );
    assert!(
        report.text.contains("callback CUDA synchronize: ")
            && report.text.contains("cpu 2385 MHz, 91.5 C, throttle 3"),
        "{}",
        report.text
    );
    assert!(report.text.contains("DDS write [us]"), "{}", report.text);
    assert!(
        report.text.contains("rmw_publish call [us]"),
        "{}",
        report.text
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

impl H {
    fn rcl_publish(&mut self, pid: u32, tid: u32, t: u64, rcl: u64, stamp: u64) {
        let p = orma_ev_publish {
            publisher: rcl,
            message: 1,
            stamp,
        };
        self.ev(pid, tid, t, ORMA_EV_RCL_PUBLISH, p, &[]);
    }

    fn rmw_publish(&mut self, pid: u32, tid: u32, t: u64, rmw: u64, ts: i64) {
        let p = orma_ev_rmw_publish {
            rmw_publisher: rmw,
            message: 1,
            timestamp: ts,
            stamp: 0,
        };
        self.ev(pid, tid, t, ORMA_EV_RMW_PUBLISH, p, &[]);
    }

    fn ipc_take(&mut self, pid: u32, tid: u32, t: u64, rcl: u64, message: u64, ts: i64) {
        let p = orma_ev_rcl_ipc_take {
            subscription: rcl,
            message,
            data: 1,
            source_timestamp: ts,
            stamp: 0,
            local: 1,
            pad: 0,
        };
        self.ev(pid, tid, t, ORMA_EV_RCL_IPC_TAKE, p, &[]);
    }

    fn loan(&mut self, pid: u32, t: u64, event: u16, endpoint: u64, message: u64, sub: bool) {
        let p = orma_ev_rcl_loan {
            endpoint,
            message,
            ret: 0,
            subscription: u32::from(sub),
        };
        self.ev(pid, pid, t, event, p, &[]);
    }

    fn handle(&mut self, pid: u32, t: u64, event: u16, handle: u64) {
        self.ev(pid, pid, t, event, orma_ev_handle { handle }, &[]);
    }
}

fn path(paths: &[PathStat], p: DeliveryPath) -> (u64, u64) {
    paths
        .iter()
        .find(|s| s.path == p)
        .map(|s| (s.takes, s.hop.as_ref().map_or(0, |h| h.max_ns)))
        .unwrap_or_default()
}

/// One process publishes /img to its own broker reader (docs/instrumentation.md 2.13): no
/// `rmw_publish` and no `rmw_take`, the broker's anchors in their place.
#[test]
fn broker_deliveries_count_pair_and_hold() {
    let mut h = H::offline();
    h.node(10, 0xa0, "both", "/");
    h.publisher(10, 0x10, 0xa0, 0x11, "/img");
    h.subscription(10, 0x20, 0xa0, "/img");
    for i in 0..5u64 {
        let t = T0 + i * 10 * MS;
        let ts = (REAL + t) as i64;
        h.rcl_publish(10, 10, t, 0x10, 0);
        let p = orma_ev_rcl_ipc_publish {
            publisher: 0x10,
            message: 1,
            source_timestamp: ts,
            readers: 1,
        };
        h.ev(10, 10, t + US, ORMA_EV_RCL_IPC_PUBLISH, p, &[]);
        h.ipc_take(10, 11, t + 40 * US, 0x20, 0x900 + i, ts);
        h.cb(10, 11, t + 43 * US, t + 50 * US, 0x23);
        h.ev(
            10,
            11,
            t + 52 * US,
            ORMA_EV_RCL_IPC_RELEASE,
            orma_ev_handle { handle: 0x900 + i },
            &[],
        );
    }
    let w = h.window(T0 + W);
    let t = topic(&w, "topic:ros:/img");
    assert_eq!(t.pub_hz, Some(5.0));
    assert_eq!(path(&t.paths, DeliveryPath::Broker), (5, 40 * US));
    assert_eq!(t.paths.len(), 1);
    let s = sub(&w, "topic:ros:/img", 10);
    assert_eq!((s.recv_hz, s.lost), (Some(5.0), Some(0)));
    assert_eq!(path(&s.paths, DeliveryPath::Broker), (5, 40 * US));
    let hold = s.hold.as_ref().unwrap();
    assert_eq!((hold.n, hold.max_ns), (5, 12 * US));
    let deliver = s.deliver.as_ref().unwrap();
    assert_eq!((deliver.n, deliver.max_ns), (5, 3 * US));
    assert_eq!(s.loaned, None);
}

/// A zenoh publisher's three ways out, as its subscriber in another process sees them.
#[test]
fn zenoh_paths_follow_the_publish() {
    let mut h = H::offline();
    h.node(20, 0xa0, "p", "/");
    h.publisher(20, 0x10, 0xa0, 0x11, "/z");
    h.node(30, 0xc0, "s", "/");
    h.subscription(30, 0x30, 0xc0, "/z");
    let ts = |i: u64| (REAL + T0 + i * 10 * MS) as i64;
    for i in 0..3u64 {
        let t = T0 + i * 10 * MS;
        match i {
            0 => {}
            1 => h.handle(20, t, ORMA_EV_ZENOH_SHM_PAYLOAD, 0x5),
            _ => {
                h.loan(20, t - 9 * US, ORMA_EV_RCL_LOAN_BORROW, 0x10, 0x700, false);
                h.loan(20, t - 4 * US, ORMA_EV_RCL_LOAN_PUBLISH, 0x10, 0x700, false);
            }
        }
        if i == 2 {
            h.rcl_publish(20, 20, t - 3 * US, 0x10, 0);
            h.handle(20, t - US, ORMA_EV_ZENOH_SHM_PAYLOAD, 0x5);
            h.rmw_publish(20, 20, t, 0x11, ts(i));
        } else {
            h.publish(20, 20, t, 0x10, 0x11, ts(i), 0);
        }
        if i == 2 {
            h.loan(30, t + 99 * US, ORMA_EV_RCL_LOAN_TAKE, 0x30, 0, true);
        }
        let p = orma_ev_rmw_take {
            rmw_subscription: 0x31,
            message: 0x800 + i,
            source_timestamp: ts(i),
            stamp: 0,
            taken: 1,
            pad: 0,
        };
        h.ev(30, 30, t + (i + 1) * 100 * US, ORMA_EV_RMW_TAKE, p, &[]);
        h.cb(30, 30, t + (i + 1) * 100 * US + US, t + 400 * US, 0x33);
        if i == 2 {
            h.loan(30, t + 410 * US, ORMA_EV_RMW_LOAN_RETURN, 0x30, 0x802, true);
        }
    }
    let w = h.window(T0 + W);
    let t = topic(&w, "topic:ros:/z");
    assert_eq!(path(&t.paths, DeliveryPath::Net), (1, 100 * US));
    assert_eq!(path(&t.paths, DeliveryPath::Shm), (1, 200 * US));
    assert_eq!(path(&t.paths, DeliveryPath::Loan), (1, 300 * US));
    assert_eq!(t.loan_hold.as_ref().unwrap().max_ns, 5 * US);
    let s = sub(&w, "topic:ros:/z", 30);
    assert_eq!((s.recv_hz, s.lost, s.loaned), (Some(3.0), Some(0), Some(1)));
    assert_eq!(s.hold.as_ref().unwrap().max_ns, 110 * US);
}

/// rclpy's anchors split its take-to-callback time and time its publish's conversion.
#[test]
fn rclpy_anchors_time_the_conversions() {
    let mut h = H::offline();
    h.node(40, 0xa0, "py", "/");
    h.publisher(40, 0x10, 0xa0, 0x11, "/py");
    h.subscription(40, 0x20, 0xa0, "/py");
    let t = T0;
    h.handle(40, t - 30 * US, ORMA_EV_RCLPY_PUBLISH_ENTER, 0x10);
    h.publish(40, 40, t, 0x10, 0x11, 7, 0);
    h.take(40, 40, t + 100 * US, 0x21, 7, 0);
    let p = orma_ev_rclpy_take {
        subscription: 0x20,
        message: 0x9,
    };
    h.ev(40, 40, t + 120 * US, ORMA_EV_RCLPY_TAKE_CONVERTED, p, &[]);
    h.cb(40, 40, t + 150 * US, t + 160 * US, 0x23);
    let w = h.window(T0 + W);
    // `publish` puts the rcl_publish 1 ns before the rmw_publish.
    let convert = topic(&w, "topic:ros:/py").py_convert.clone().unwrap();
    assert_eq!(convert.max_ns, 30 * US - 1);
    let s = sub(&w, "topic:ros:/py", 40);
    assert_eq!(s.py_convert.as_ref().unwrap().max_ns, 20 * US);
    assert_eq!(s.deliver.as_ref().unwrap().max_ns, 50 * US);
    assert_eq!(path(&s.paths, DeliveryPath::Net), (1, 100 * US));
    // A loaned publish converts into the loan before rcl_publish_loaned_message.
    let t = T0 + W + 10 * MS;
    h.loan(40, t - 50 * US, ORMA_EV_RCL_LOAN_BORROW, 0x10, 0x700, false);
    h.handle(40, t - 40 * US, ORMA_EV_RCLPY_PUBLISH_ENTER, 0x10);
    h.loan(
        40,
        t - 10 * US,
        ORMA_EV_RCL_LOAN_PUBLISH,
        0x10,
        0x700,
        false,
    );
    h.publish(40, 40, t, 0x10, 0x11, 8, 0);
    let w = h.window(T0 + 2 * W);
    let t = topic(&w, "topic:ros:/py");
    assert_eq!(t.py_convert.as_ref().unwrap().max_ns, 40 * US - 1);
    assert_eq!(t.loan_hold.as_ref().unwrap().max_ns, 40 * US);
}

/// A context switch between `rcl_publish` and `rmw_publish`, or the uprobe's first read of the
/// rmw publisher's topic there, is not a publish of the rcl ABI: the message counts once and the
/// topic keeps its pairing (each once counted it twice and lost one).
#[test]
fn a_switch_or_topic_read_inside_a_publish_does_not_count_it_twice() {
    let mut h = H::offline();
    h.node(20, 0xa0, "p", "/");
    h.publisher(20, 0x10, 0xa0, 0x11, "/s");
    h.node(30, 0xc0, "s", "/");
    h.subscription(30, 0x30, 0xc0, "/s");
    for i in 0..10u64 {
        let t = T0 + i * 10 * MS;
        h.rcl_publish(20, 20, t - 3 * US, 0x10, 0);
        if i == 0 {
            let p = orma_ev_rmw_topic { rmw_handle: 0x11 };
            h.ev(20, 20, t - 2 * US, ORMA_EV_RMW_PUBLISHER_TOPIC, p, &[b"/s"]);
        }
        if i % 2 == 1 {
            h.switch(20, 20, t - 2 * US, 7);
            h.switch(7, 7, t - US, 20);
        }
        h.rmw_publish(20, 20, t, 0x11, 1 + i as i64);
        h.take(30, 30, t + 100 * US, 0x31, 1 + i as i64, 0);
    }
    let mut pubs = 0.0;
    let mut lost = 0;
    for k in 1..=4 {
        let w = h.window(T0 + k * W);
        pubs += topic(&w, "topic:ros:/s").pub_hz.unwrap_or(0.0);
        lost += sub(&w, "topic:ros:/s", 30).lost.unwrap_or(0);
    }
    assert_eq!((pubs, lost), (10.0, 0));
}
