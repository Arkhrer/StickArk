//! Finds the cheapest way to split a network in two.
//!
//! Imagine water going from a source to a drain through pipes. The pipes that
//! limit how much gets there are also the cheapest ones to cut to separate the
//! two sides. So this sends as much water as possible (Dinic's algorithm), and
//! what the source can still reach after that is its side.

use std::collections::VecDeque;

/// Capacities are integers, so that the result is always exact.
pub struct Network {
    /// How much more each node can still get from the source or, when negative,
    /// how much it can still send to the drain.
    balance: Vec<i64>,
    /// The last pipe added to each node.
    last_pipe: Vec<Option<usize>>,
    /// In pairs: the way there and the way back, one after the other.
    pipes: Vec<Pipe>,
}

struct Pipe {
    to: usize,
    /// How much more can go through.
    room: i64,
    /// The pipe added before this one to the same node.
    previous: Option<usize>,
}

impl Network {
    pub fn new(nodes: usize) -> Self {
        Self {
            balance: vec![0; nodes],
            last_pipe: vec![None; nodes],
            pipes: Vec::new(),
        }
    }

    /// How much it costs to leave a node on the side of the drain and on the side
    /// of the source. It adds to what the node already had.
    pub fn attach(&mut self, node: usize, to_source: i64, to_drain: i64) {
        // what is common to both goes straight through, whatever the side
        self.balance[node] += to_source - to_drain;
    }

    /// How much it costs to leave these two nodes on different sides.
    pub fn connect(&mut self, a: usize, b: usize, cost: i64) {
        for (from, to) in [(a, b), (b, a)] {
            let previous = self.last_pipe[from].replace(self.pipes.len());
            self.pipes.push(Pipe {
                to,
                room: cost,
                previous,
            });
        }
    }

    /// Whether each node ends on the side of the source.
    pub fn split(mut self) -> Vec<bool> {
        loop {
            let (levels, finished) = self.levels();
            if finished {
                return levels.into_iter().map(|level| level.is_some()).collect();
            }
            self.fill(&levels);
        }
    }

    /// The distance from the source to each node it can reach, and whether the
    /// drain is out of reach.
    fn levels(&self) -> (Vec<Option<u32>>, bool) {
        let mut levels = vec![None; self.balance.len()];
        let mut queue = VecDeque::new();
        for (node, &balance) in self.balance.iter().enumerate() {
            if balance > 0 {
                levels[node] = Some(0);
                queue.push_back((node, 0));
            }
        }
        let mut goal = None; // the closest that the drain is
        while let Some((node, level)) = queue.pop_front() {
            if goal.is_some_and(|goal| level > goal) {
                break; // no path needs to go beyond it
            }
            if self.balance[node] < 0 {
                goal = Some(level);
            }
            let mut next = self.last_pipe[node];
            while let Some(pipe) = next.map(|pipe| &self.pipes[pipe]) {
                if pipe.room > 0 && levels[pipe.to].is_none() {
                    levels[pipe.to] = Some(level + 1);
                    queue.push_back((pipe.to, level + 1));
                }
                next = pipe.previous;
            }
        }
        (levels, goal.is_none())
    }

    /// Sends all that fits through paths that only go forward in the levels.
    fn fill(&mut self, levels: &[Option<u32>]) {
        // a pipe that failed once will not work again in this round
        let mut untried = self.last_pipe.clone();
        let mut path: Vec<usize> = Vec::new(); // pipes
        for source in 0..self.balance.len() {
            let mut node = source;
            while self.balance[source] > 0 {
                if self.balance[node] < 0 {
                    self.send(source, node, &path);
                    path.clear();
                    node = source;
                    continue;
                }
                let Some(pipe) = untried[node] else {
                    // a dead end: goes one step back
                    let Some(pipe) = path.pop() else { break };
                    node = self.pipes[pipe ^ 1].to;
                    untried[node] = self.pipes[pipe].previous;
                    continue;
                };
                let Pipe { to, room, previous } = self.pipes[pipe];
                if room > 0 && levels[to] == levels[node].map(|level| level + 1) {
                    path.push(pipe);
                    node = to;
                } else {
                    untried[node] = previous;
                }
            }
            path.clear();
        }
    }

    fn send(&mut self, source: usize, drain: usize, path: &[usize]) {
        let limit = path.iter().map(|&pipe| self.pipes[pipe].room).min();
        let amount = self.balance[source]
            .min(-self.balance[drain])
            .min(limit.unwrap_or(i64::MAX));
        self.balance[source] -= amount;
        self.balance[drain] += amount;
        for &pipe in path {
            self.pipes[pipe].room -= amount;
            self.pipes[pipe ^ 1].room += amount; // it can be sent back later
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_at_the_weakest_link() {
        let mut network = Network::new(4);
        network.attach(0, 100, 0);
        network.attach(3, 0, 100);
        for (node, cost) in [(0, 9), (1, 2), (2, 9)] {
            network.connect(node, node + 1, cost);
        }
        assert_eq!(network.split(), [true, true, false, false]);
    }

    /// Compares with trying every possible split of small networks.
    #[test]
    fn finds_the_cheapest_split() {
        const NODES: usize = 7;
        let mut seed: u64 = 7;
        let mut random = |limit: i64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as i64 % limit
        };
        for _ in 0..200 {
            let ends: Vec<(i64, i64)> = (0..NODES).map(|_| (random(20), random(20))).collect();
            let links: Vec<(usize, usize, i64)> = (0..12)
                .map(|_| {
                    let a = random(NODES as i64) as usize;
                    let b = (a + 1 + random(NODES as i64 - 1) as usize) % NODES;
                    (a, b, random(15))
                })
                .collect();
            let cost = |side: &dyn Fn(usize) -> bool| -> i64 {
                let ends = ends.iter().enumerate();
                let ends = ends.map(|(node, end)| if side(node) { end.1 } else { end.0 });
                let cut = links.iter().filter(|(a, b, _)| side(*a) != side(*b));
                ends.sum::<i64>() + cut.map(|link| link.2).sum::<i64>()
            };
            let mut network = Network::new(NODES);
            for (node, &(to_source, to_drain)) in ends.iter().enumerate() {
                network.attach(node, to_source, to_drain);
            }
            for &(a, b, cost) in &links {
                network.connect(a, b, cost);
            }
            let split = network.split();
            let cheapest = (0..1 << NODES).map(|sides: u32| cost(&|node| sides >> node & 1 == 1));
            assert_eq!(Some(cost(&|node| split[node])), cheapest.min());
        }
    }
}
