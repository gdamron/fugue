//! Ordering a graph's modules: strongly-connected components, the order
//! each sample visits them in, and which edges read the sample before.

use super::ProcessGroup;

/// Computes strongly-connected components of `adj` (downstream adjacency) via
/// an iterative Tarjan's algorithm.
///
/// Returns each component's members, the components in **topological order**
/// (sources before sinks).
fn tarjan_scc(adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    const UNVISITED: usize = usize::MAX;

    let n = adj.len();
    let mut index = vec![UNVISITED; n];
    let mut low = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut scc_stack: Vec<usize> = Vec::new();
    let mut comps: Vec<Vec<usize>> = Vec::new();
    let mut next_index = 0usize;

    for start in 0..n {
        if index[start] != UNVISITED {
            continue;
        }

        // Explicit call stack of (node, next-child-cursor).
        let mut call_stack: Vec<(usize, usize)> = vec![(start, 0)];
        while let Some((v, cursor)) = call_stack.last_mut() {
            let v = *v;
            if *cursor == 0 {
                index[v] = next_index;
                low[v] = next_index;
                next_index += 1;
                scc_stack.push(v);
                on_stack[v] = true;
            }

            if *cursor < adj[v].len() {
                let w = adj[v][*cursor];
                *cursor += 1;
                if index[w] == UNVISITED {
                    call_stack.push((w, 0));
                } else if on_stack[w] && index[w] < low[v] {
                    low[v] = index[w];
                }
            } else {
                // Finished exploring v's children.
                if low[v] == index[v] {
                    let mut comp = Vec::new();
                    loop {
                        let w = scc_stack.pop().unwrap();
                        on_stack[w] = false;
                        comp.push(w);
                        if w == v {
                            break;
                        }
                    }
                    comps.push(comp);
                }
                call_stack.pop();
                if let Some((parent, _)) = call_stack.last() {
                    let parent = *parent;
                    if low[v] < low[parent] {
                        low[parent] = low[v];
                    }
                }
            }
        }
    }

    // Tarjan finalizes SCCs in reverse topological order; flip to topological.
    comps.reverse();
    comps
}

/// Reverse post-order of a depth-first walk along `adj` (downstream
/// adjacency), starting from each unvisited node in index order and
/// following edges in list order: a topological order when `adj` has no
/// loop, and the per-sample order of a feedback group's members when it
/// has.
pub(crate) fn topological_order(adj: &[Vec<usize>]) -> Vec<usize> {
    topological_order_from(adj, &[])
}

/// [`topological_order`], with the walk starting from `first`, in order,
/// before the rest in index order: where the graph is entered decides
/// which route of a loop it reaches last, and so which is delayed.
pub(crate) fn topological_order_from(adj: &[Vec<usize>], first: &[usize]) -> Vec<usize> {
    let n = adj.len();
    // 0 = unvisited, 1 = on stack (in progress), 2 = finished.
    let mut state = vec![0_u8; n];
    let mut order: Vec<usize> = Vec::with_capacity(n);

    for start in first.iter().copied().chain(0..n) {
        if state[start] != 0 {
            continue;
        }

        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        state[start] = 1;

        while let Some((node, idx)) = stack.last_mut() {
            let node = *node;
            if *idx < adj[node].len() {
                let next = adj[node][*idx];
                *idx += 1;
                // Back-edge (on stack) or already finished: skip.
                if state[next] == 0 {
                    state[next] = 1;
                    stack.push((next, 0));
                }
            } else {
                let (finished, _) = stack.pop().unwrap();
                state[finished] = 2;
                order.push(finished);
            }
        }
    }

    order.reverse();
    order
}

/// [`topological_order_from`], leaving out each edge of `held` (`(from, to)`)
/// that stays inside a loop. The loop hears a held output a sample late (see
/// [`is_back_edge`]), so nothing in it waits for the module holding it, and
/// that module runs after what feeds it.
pub(crate) fn order_past_held(
    adj: &[Vec<usize>],
    held: &[(usize, usize)],
    first: &[usize],
) -> Vec<usize> {
    if held.is_empty() {
        return topological_order_from(adj, first);
    }
    let mut component = vec![0; adj.len()];
    for (index, members) in tarjan_scc(adj).iter().enumerate() {
        for &member in members {
            component[member] = index;
        }
    }
    let mut heard_at_once = adj.to_vec();
    for &(from, to) in held {
        let edges = &mut heard_at_once[from];
        let edge = edges.iter().position(|&next| next == to);
        if let Some(edge) = edge.filter(|_| component[from] == component[to]) {
            edges.remove(edge);
        }
    }
    topological_order_from(&heard_at_once, first)
}

/// Each node's position in `order`.
pub(crate) fn positions(order: &[usize]) -> Vec<usize> {
    let mut pos = vec![0usize; order.len()];
    for (i, &m) in order.iter().enumerate() {
        pos[m] = i;
    }
    pos
}

/// The process groups of `adj`: its strongly-connected components in
/// topological order, each member list ordered by `pos` (see
/// [`topological_order`]), and a group a feedback group when it has more
/// than one member or a self-loop. Returns the groups and the group of
/// each node.
pub(crate) fn process_groups(adj: &[Vec<usize>], pos: &[usize]) -> (Vec<ProcessGroup>, Vec<usize>) {
    let groups: Vec<ProcessGroup> = tarjan_scc(adj)
        .into_iter()
        .map(|mut members| {
            members.sort_by_key(|&m| pos[m]);
            let feedback = members.len() > 1 || adj[members[0]].contains(&members[0]);
            ProcessGroup {
                members,
                feedback,
                chunks: None,
                held: Vec::new(),
            }
        })
        .collect();
    let mut group_of = vec![0; adj.len()];
    for (g, group) in groups.iter().enumerate() {
        for &m in &group.members {
            group_of[m] = g;
        }
    }
    (groups, group_of)
}

/// Whether a route from `from` to `to` is a back-edge, whose destination
/// reads the source's previous sample: both in one group, with the source
/// processed at or after the destination in the per-sample order, or its
/// output `held` (see [`crate::Module::held_output`]).
pub(crate) fn is_back_edge(
    group_of: &[usize],
    pos: &[usize],
    (from, to): (usize, usize),
    held: bool,
) -> bool {
    group_of[from] == group_of[to] && (held || pos[from] >= pos[to])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The groups of `adj`, each its members and whether it feeds back.
    fn groups(adj: &[Vec<usize>]) -> Vec<(Vec<usize>, bool)> {
        let pos = positions(&topological_order(adj));
        let (groups, group_of) = process_groups(adj, &pos);
        for (index, group) in groups.iter().enumerate() {
            assert!(group
                .members
                .iter()
                .all(|&member| group_of[member] == index));
        }
        (groups.into_iter())
            .map(|group| (group.members, group.feedback))
            .collect()
    }

    #[test]
    fn no_modules_make_no_groups() {
        assert!(groups(&[]).is_empty());
    }

    #[test]
    fn a_module_feeding_itself_is_a_feedback_group_of_one() {
        assert_eq!(
            groups(&[vec![0, 1], vec![]]),
            [(vec![0], true), (vec![1], false)]
        );
    }

    #[test]
    fn two_loops_joined_by_a_chain_run_in_order() {
        // 3 <-> 4 feeds 0, which feeds 1 <-> 2.
        let adj = [vec![1], vec![2], vec![1], vec![4], vec![3, 0]];
        assert_eq!(
            groups(&adj),
            [(vec![3, 4], true), (vec![0], false), (vec![1, 2], true)]
        );
    }

    #[test]
    fn a_loop_inside_a_loop_is_one_group() {
        // 0 -> 1 -> 2 -> 0, with 1 <-> 2 inside.
        assert_eq!(
            groups(&[vec![1], vec![2], vec![0, 1]]),
            [(vec![0, 1, 2], true)]
        );
    }

    #[test]
    fn where_a_loop_is_entered_decides_which_edge_is_delayed() {
        let adj = [vec![1], vec![0]];
        let delayed = |first: &[usize]| {
            let pos = positions(&topological_order_from(&adj, first));
            let (_, group_of) = process_groups(&adj, &pos);
            [(0, 1), (1, 0)].map(|edge| is_back_edge(&group_of, &pos, edge, false))
        };
        assert_eq!(delayed(&[]), [false, true]);
        assert_eq!(delayed(&[1]), [true, false]);
    }

    /// The order of `adj` past the `held` edges, which must be the same
    /// wherever the walk starts.
    fn past_held(adj: &[Vec<usize>], held: &[(usize, usize)]) -> Vec<usize> {
        let order = order_past_held(adj, held, &[]);
        for first in 0..adj.len() {
            assert_eq!(order_past_held(adj, held, &[first]), order, "from {first}");
        }
        order
    }

    #[test]
    fn a_loop_past_a_held_output_runs_the_same_from_anywhere() {
        // 1 holds what 2 then 0 work out from it.
        let adj = [vec![1], vec![2], vec![0]];
        assert_eq!(past_held(&adj, &[(1, 2)]), [2, 0, 1]);
    }

    #[test]
    fn a_held_output_beside_another_edge_leaves_that_edge_in_order() {
        // 0 feeds 1 from a held output and from another; 1 feeds it back.
        let adj = [vec![1, 1], vec![0]];
        assert_eq!(order_past_held(&adj, &[(0, 1)], &[]), [0, 1]);
    }

    #[test]
    fn a_held_output_leaves_the_edges_out_of_its_loop_in_order() {
        // 0 <-> 1, and 0 feeds the loop 2 <-> 3 at 3.
        let adj = [vec![1, 3], vec![0], vec![3], vec![2]];
        let order = order_past_held(&adj, &[(0, 1), (0, 3)], &[]);
        assert_eq!(order, [1, 0, 3, 2]);
    }

    #[test]
    fn a_held_edge_is_delayed_inside_its_loop_only() {
        let (group_of, pos) = ([0, 0, 1], [0, 1, 2]);
        assert!(is_back_edge(&group_of, &pos, (0, 1), true));
        assert!(!is_back_edge(&group_of, &pos, (0, 1), false));
        assert!(!is_back_edge(&group_of, &pos, (1, 2), true));
    }
}
