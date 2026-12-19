//! The processes the windows of this session showed, from the first window to the last alive one
//! (design 20.17.11). Clients judge restarts from them; nothing here judges.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use orma_proto::msg::{Life, Window};

/// Ended lives kept; older ones are counted in `dropped`.
pub(super) const MAX_ENDED: usize = 64;

#[derive(Default)]
pub(super) struct Lives {
    alive: BTreeMap<String, Life>,
    ended: VecDeque<Life>,
    pub(super) dropped: u64,
}

/// `p:<pid>:<start>`.
fn pid_start(id: &str) -> Option<(u32, u64)> {
    let mut parts = id.split(':').skip(1);
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

impl Lives {
    /// Takes in `w`; `alive(pid, start)` says whether a process the window no longer lists still
    /// runs. Whether a client must hear of it: a process came, ended or showed a new node.
    pub(super) fn update(&mut self, w: &Window, alive: impl Fn(u32, u64) -> bool) -> bool {
        let t = w.t_mono_ns;
        let mut changed = false;
        let mut listed = BTreeSet::new();
        for p in &w.processes {
            listed.insert(p.id.clone());
            let nodes = w.nodes.iter().filter(|n| n.pid == p.pid).map(|n| &n.fqn);
            let life = self.alive.entry(p.id.clone()).or_insert_with(|| {
                changed = true;
                Life {
                    id: p.id.clone(),
                    comm: p.comm.clone(),
                    nodes: Vec::new(),
                    first_t_mono_ns: t,
                    last_t_mono_ns: t,
                    ended: false,
                }
            });
            for n in nodes {
                if let Err(at) = life.nodes.binary_search(n) {
                    life.nodes.insert(at, n.clone());
                    changed = true;
                }
            }
            if p.exited {
                self.end(&p.id.clone());
                changed = true;
            } else {
                life.last_t_mono_ns = t;
            }
        }
        let gone: Vec<String> = self
            .alive
            .keys()
            .filter(|id| !listed.contains(*id))
            .filter(|id| pid_start(id).is_none_or(|(pid, start)| !alive(pid, start)))
            .cloned()
            .collect();
        for id in gone {
            self.end(&id);
            changed = true;
        }
        changed
    }

    fn end(&mut self, id: &str) {
        let Some(mut life) = self.alive.remove(id) else {
            return;
        };
        life.ended = true;
        self.ended.push_back(life);
        if self.ended.len() > MAX_ENDED {
            self.ended.pop_front();
            self.dropped += 1;
        }
    }

    /// The ended lives in the order they ended, then the alive ones.
    pub(super) fn list(&self) -> Vec<Life> {
        self.ended
            .iter()
            .chain(self.alive.values())
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(t: u64, procs: &[(u32, u64, &str, Option<&str>, bool)]) -> Window {
        let mut w: Window = serde_json::from_str(include_str!(
            "../../../../../common/orma_proto/golden/server/window.json"
        ))
        .map(|m: orma_proto::msg::ServerMessage| match m {
            orma_proto::msg::ServerMessage::Window(w) => *w,
            _ => panic!("not a window"),
        })
        .unwrap();
        let (p0, n0) = (w.processes[0].clone(), w.nodes[0].clone());
        w.t_mono_ns = t;
        w.processes.clear();
        w.nodes.clear();
        for &(pid, start, comm, node, exited) in procs {
            let mut p = p0.clone();
            (p.id, p.pid, p.comm, p.exited) =
                (format!("p:{pid}:{start}"), pid, comm.into(), exited);
            w.processes.push(p);
            if let Some(fqn) = node {
                let mut n = n0.clone();
                (n.pid, n.fqn) = (pid, fqn.into());
                w.nodes.push(n);
            }
        }
        w
    }

    #[test]
    fn a_life_runs_from_its_first_window_to_its_last_alive_one() {
        let mut lives = Lives::default();
        let never = |_, _| false;
        assert!(lives.update(&window(1, &[(10, 5, "cam", None, false)]), never));
        assert!(lives.update(&window(2, &[(10, 5, "cam", Some("/cam"), false)]), never));
        assert!(!lives.update(&window(3, &[(10, 5, "cam", Some("/cam"), false)]), never));
        assert!(lives.update(&window(4, &[(10, 5, "cam", Some("/cam"), true)]), never));
        let l = &lives.list()[0];
        assert_eq!((l.first_t_mono_ns, l.last_t_mono_ns, l.ended), (1, 3, true));
        assert_eq!(l.nodes, ["/cam"]);
    }

    #[test]
    fn a_process_left_out_of_the_window_ends_only_when_proc_says_so() {
        let mut lives = Lives::default();
        lives.update(&window(1, &[(10, 5, "cam", None, false)]), |_, _| true);
        assert!(!lives.update(&window(2, &[]), |pid, start| (pid, start) == (10, 5)));
        assert!(!lives.list()[0].ended, "deselected, still running");
        assert!(lives.update(&window(3, &[]), |_, _| false));
        let l = &lives.list()[0];
        assert_eq!((l.last_t_mono_ns, l.ended), (1, true));
    }

    #[test]
    fn ended_lives_are_bounded_and_the_dropped_counted() {
        let mut lives = Lives::default();
        for i in 0..MAX_ENDED as u32 + 3 {
            let t = u64::from(i) * 2;
            lives.update(&window(t, &[(100 + i, 1, "tool", None, false)]), |_, _| {
                false
            });
            lives.update(
                &window(t + 1, &[(100 + i, 1, "tool", None, true)]),
                |_, _| false,
            );
        }
        assert_eq!(lives.list().len(), MAX_ENDED);
        assert_eq!(lives.dropped, 3);
        assert_eq!(lives.list()[0].id, "p:103:1");
    }
}
