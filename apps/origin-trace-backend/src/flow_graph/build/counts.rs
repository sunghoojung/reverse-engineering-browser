//! A plan's counts: what `attach` and `weigh` add along it and `detach`
//! takes back, so every count a plan adds it can take back exactly.
use super::{Graph, Plan};
use crate::flow_graph::records::{Counts, Delta, Scan, Walk, add};
use std::collections::BTreeMap;

fn subtract<K: PartialEq>(counts: &mut Counts<K>, key: K, by: u64) {
    if let Some(at) = counts.iter().position(|(k, _)| *k == key) {
        counts[at].1 -= by;
        if counts[at].1 == 0 {
            counts.swap_remove(at);
        }
    }
}

fn take_map(map: &mut BTreeMap<u64, u64>, key: u64, by: u64) {
    if let Some(count) = map.get_mut(&key) {
        *count -= by;
        if *count == 0 {
            map.remove(&key);
        }
    }
}

impl Graph {
    /// Adds a walk's whole counts along its plan, and the sinks it reached.
    pub fn attach(&mut self, plan: &mut Plan, walk: &Walk, scan: &Scan) {
        let weight = walk.occurrences;
        for &node in &plan.members {
            let node = &mut self.nodes[node as usize];
            node.hits += weight;
            node.stacks += 1;
        }
        for &edge in &plan.edges {
            let edge = &mut self.edges[edge as usize];
            edge.count += weight;
            edge.stacks += 1;
        }
        if let Some(innermost) = plan.innermost {
            self.nodes[innermost as usize].leaves += weight;
            for &(task, count) in &walk.schedules {
                add(&mut self.nodes[innermost as usize].schedules, task, count);
            }
            let context = &mut self.contexts[self.nodes[innermost as usize].context as usize];
            for &(frame, count) in &walk.frames {
                *context.frames.entry(frame).or_default() += count;
            }
            for &(tab, count) in &walk.tabs {
                *context.tabs.entry(tab).or_default() += count;
            }
            for &(sink, count) in &walk.sinks {
                let (node, edge) = self.sink_edge(innermost, sink, scan);
                let edge_at = &mut self.edges[edge as usize];
                edge_at.count += count;
                edge_at.stacks += 1;
                self.nodes[node as usize].hits += count;
                self.nodes[node as usize].stacks += 1;
                plan.sinks.push((sink, node, edge));
            }
        }
        if let Some(entry) = plan.entry {
            self.nodes[entry as usize].entries += weight;
        }
        if let Some(cut) = plan.cut {
            self.nodes[cut as usize].chain_cut += 1;
        }
        if let Some((node, state, task)) = plan.end {
            add(
                &mut self.nodes[node as usize].chain_ends,
                (state, task),
                weight,
            );
        }
        if let Some(reason) = plan.reason {
            *self.unresolved.entry(reason).or_default() += 1;
        }
        if plan.segments_missing != 0 {
            *self.unresolved.entry("segment_not_retained").or_default() +=
                u64::from(plan.segments_missing);
        }
        self.decoded += u64::from(plan.retained);
        self.occurrences += weight;
        self.planned += 1;
    }

    /// Takes back everything `attach` and later `weigh` calls added for this
    /// walk, whose counts are now its whole counts.
    pub fn detach(&mut self, plan: &Plan, walk: &Walk) {
        let weight = walk.occurrences;
        for &node in &plan.members {
            let node = &mut self.nodes[node as usize];
            node.hits -= weight;
            node.stacks -= 1;
        }
        for &edge in &plan.edges {
            let edge = &mut self.edges[edge as usize];
            edge.count -= weight;
            edge.stacks -= 1;
        }
        if let Some(innermost) = plan.innermost {
            self.nodes[innermost as usize].leaves -= weight;
            for &(task, count) in &walk.schedules {
                subtract(&mut self.nodes[innermost as usize].schedules, task, count);
            }
            let context = &mut self.contexts[self.nodes[innermost as usize].context as usize];
            for &(frame, count) in &walk.frames {
                take_map(&mut context.frames, frame, count);
            }
            for &(tab, count) in &walk.tabs {
                take_map(&mut context.tabs, tab, count);
            }
            for &(sink, node, edge) in &plan.sinks {
                let count = walk
                    .sinks
                    .iter()
                    .find(|(s, _)| *s == sink)
                    .map_or(0, |(_, count)| *count);
                let edge = &mut self.edges[edge as usize];
                edge.count -= count;
                edge.stacks -= 1;
                self.nodes[node as usize].hits -= count;
                self.nodes[node as usize].stacks -= 1;
            }
        }
        if let Some(entry) = plan.entry {
            self.nodes[entry as usize].entries -= weight;
        }
        if let Some(cut) = plan.cut {
            self.nodes[cut as usize].chain_cut -= 1;
        }
        if let Some((node, state, task)) = plan.end {
            subtract(
                &mut self.nodes[node as usize].chain_ends,
                (state, task),
                weight,
            );
        }
        if let Some(reason) = plan.reason
            && let Some(count) = self.unresolved.get_mut(reason)
        {
            *count -= 1;
            if *count == 0 {
                self.unresolved.remove(reason);
            }
        }
        if plan.segments_missing != 0
            && let Some(count) = self.unresolved.get_mut("segment_not_retained")
        {
            *count -= u64::from(plan.segments_missing);
            if *count == 0 {
                self.unresolved.remove("segment_not_retained");
            }
        }
        self.decoded -= u64::from(plan.retained);
        self.occurrences -= weight;
        self.planned -= 1;
    }

    /// Adds what a walk's records added since its plan last took its counts.
    pub fn weigh(&mut self, plan: &mut Plan, delta: &Delta, scan: &Scan) {
        let weight = delta.occurrences;
        for &node in &plan.members {
            self.nodes[node as usize].hits += weight;
        }
        for &edge in &plan.edges {
            self.edges[edge as usize].count += weight;
        }
        if let Some(innermost) = plan.innermost {
            self.nodes[innermost as usize].leaves += weight;
            for &(task, count) in &delta.schedules {
                add(&mut self.nodes[innermost as usize].schedules, task, count);
            }
            let context = &mut self.contexts[self.nodes[innermost as usize].context as usize];
            for &(frame, count) in &delta.frames {
                *context.frames.entry(frame).or_default() += count;
            }
            for &(tab, count) in &delta.tabs {
                *context.tabs.entry(tab).or_default() += count;
            }
            for &(sink, count) in &delta.sinks {
                let (node, edge) = match plan.sinks.iter().find(|(s, _, _)| *s == sink) {
                    Some(&(_, node, edge)) => (node, edge),
                    None => {
                        let (node, edge) = self.sink_edge(innermost, sink, scan);
                        self.edges[edge as usize].stacks += 1;
                        self.nodes[node as usize].stacks += 1;
                        plan.sinks.push((sink, node, edge));
                        (node, edge)
                    }
                };
                self.edges[edge as usize].count += count;
                self.nodes[node as usize].hits += count;
            }
        }
        if let Some(entry) = plan.entry {
            self.nodes[entry as usize].entries += weight;
        }
        if let Some((node, state, task)) = plan.end {
            add(
                &mut self.nodes[node as usize].chain_ends,
                (state, task),
                weight,
            );
        }
        self.occurrences += weight;
    }
}
