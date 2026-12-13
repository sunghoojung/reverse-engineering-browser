#include "heap_snapshot_internal.hpp"

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <limits>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace reb {
namespace heap_snapshot_detail {
namespace {

bool IsWeakEdge(const SnapshotData& data,
                const std::size_t edge_offset,
                const std::size_t edge_type_field) noexcept {
  return EdgeTypeAt(data, edge_offset, edge_type_field) == "weak";
}

struct DfsFrame final {
  GraphIndex node = 0;
  GraphIndex next_edge = 0;
  GraphIndex end_edge = 0;
};

DfsFrame MakeDfsFrame(const SnapshotData& data,
                      const SnapshotLayout& layout,
                      const std::vector<GraphIndex>& edge_starts,
                      const GraphIndex node) noexcept {
  const GraphIndex first_edge = edge_starts[node];
  const std::uint64_t count_value =
      data.nodes[static_cast<std::size_t>(node) * layout.node_width + layout.node_edge_count_field];
  const GraphIndex count = static_cast<GraphIndex>(count_value);
  return {node, first_edge,
          std::min(static_cast<GraphIndex>(layout.stored_edges),
                   static_cast<GraphIndex>(first_edge + count))};
}

}  // namespace

std::string BoundedText(const std::string_view value, const std::size_t limit) {
  if (value.size() <= limit) {
    return std::string(value);
  }
  if (limit <= 3) {
    return std::string(value.substr(0, limit));
  }
  std::string output(value.substr(0, limit - 3));
  output.append("...");
  return output;
}

std::string_view EdgeTypeAt(const SnapshotData& data,
                            const std::size_t edge_offset,
                            const std::size_t edge_type_field) noexcept {
  const std::uint64_t type_index = data.edges[edge_offset + edge_type_field];
  return type_index < data.edge_types.size()
             ? std::string_view(data.edge_types[static_cast<std::size_t>(type_index)])
             : std::string_view("unknown");
}

bool BuildEdgeStarts(const SnapshotData& data,
                     const SnapshotLayout& layout,
                     std::vector<GraphIndex>& edge_starts,
                     std::string& error) {
  edge_starts.assign(layout.stored_nodes, 0);
  GraphIndex edge_cursor = 0;
  for (std::size_t ordinal = 0; ordinal < layout.stored_nodes; ++ordinal) {
    edge_starts[ordinal] = edge_cursor;
    const std::uint64_t count =
        data.nodes[ordinal * layout.node_width + layout.node_edge_count_field];
    if (count > static_cast<std::uint64_t>(kNoGraphIndex - edge_cursor)) {
      error = "Heap snapshot edge counts overflow the native index";
      return false;
    }
    edge_cursor += static_cast<GraphIndex>(count);
  }
  if (!data.edge_values_truncated && edge_cursor != layout.stored_edges) {
    error = "Heap snapshot node edge counts do not match its edge array";
    return false;
  }
  return true;
}

std::uint64_t SaturatingAdd(const std::uint64_t left,
                            const std::uint64_t right,
                            bool& saturated) noexcept {
  if (right > std::numeric_limits<std::uint64_t>::max() - left) {
    saturated = true;
    return std::numeric_limits<std::uint64_t>::max();
  }
  return left + right;
}

bool EdgeTarget(const SnapshotData& data,
                const SnapshotLayout& layout,
                const std::size_t edge_ordinal,
                GraphIndex& target) noexcept {
  if (edge_ordinal >= layout.stored_edges) {
    return false;
  }
  const std::size_t edge_offset = edge_ordinal * layout.edge_width;
  if (IsWeakEdge(data, edge_offset, layout.edge_type_field)) {
    return false;
  }
  const std::uint64_t raw_target = data.edges[edge_offset + layout.edge_target_field];
  if (raw_target % layout.node_width != 0) {
    return false;
  }
  const std::uint64_t target_ordinal = raw_target / layout.node_width;
  if (target_ordinal >= layout.stored_nodes ||
      target_ordinal >= std::numeric_limits<GraphIndex>::max()) {
    return false;
  }
  target = static_cast<GraphIndex>(target_ordinal);
  return true;
}

bool BuildSnapshotSummary(const std::filesystem::path& snapshot_path,
                          SnapshotSummary& summary,
                          std::string& error) {
  SnapshotData data;
  SnapshotLayout layout;
  SnapshotStats stats;
  if (!LoadSnapshot(snapshot_path, data, layout, stats, error)) {
    return false;
  }
  summary = {};
  summary.stats = stats;
  if (layout.stored_nodes == 0) {
    summary.strings = std::move(data.strings);
    summary.node_types = std::move(data.node_types);
    return true;
  }
  if (layout.stored_nodes >= std::numeric_limits<GraphIndex>::max()) {
    error = "Heap snapshot node index exceeds the native dominator format";
    return false;
  }

  std::vector<GraphIndex> edge_starts;
  if (!BuildEdgeStarts(data, layout, edge_starts, error)) {
    return false;
  }

  std::vector<GraphIndex> node_to_dfs(layout.stored_nodes, 0);
  std::vector<GraphIndex> vertex(2, 0);
  std::vector<GraphIndex> parent(2, 0);
  vertex.reserve(layout.stored_nodes + 1);
  parent.reserve(layout.stored_nodes + 1);
  node_to_dfs[0] = 1;
  vertex[1] = 0;
  std::vector<DfsFrame> dfs_stack;
  dfs_stack.reserve(std::min(layout.stored_nodes, kInitialBfsQueueReserve));
  dfs_stack.push_back(MakeDfsFrame(data, layout, edge_starts, 0));
  while (!dfs_stack.empty()) {
    DfsFrame& frame = dfs_stack.back();
    if (frame.next_edge >= frame.end_edge) {
      dfs_stack.pop_back();
      continue;
    }
    GraphIndex target = 0;
    if (!EdgeTarget(data, layout, frame.next_edge++, target) || node_to_dfs[target] != 0) {
      continue;
    }
    const GraphIndex dfs_number = static_cast<GraphIndex>(vertex.size());
    node_to_dfs[target] = dfs_number;
    vertex.push_back(target);
    parent.push_back(node_to_dfs[frame.node]);
    dfs_stack.push_back(MakeDfsFrame(data, layout, edge_starts, target));
  }
  const GraphIndex reachable = static_cast<GraphIndex>(vertex.size() - 1);
  summary.reachable_nodes = reachable;

  std::vector<GraphIndex> predecessor_counts(static_cast<std::size_t>(reachable) + 2, 0);
  for (GraphIndex dfs_number = 1; dfs_number <= reachable; ++dfs_number) {
    const GraphIndex node = vertex[dfs_number];
    const DfsFrame frame = MakeDfsFrame(data, layout, edge_starts, node);
    for (std::size_t edge = frame.next_edge; edge < frame.end_edge; ++edge) {
      GraphIndex target = 0;
      if (!EdgeTarget(data, layout, edge, target)) {
        continue;
      }
      const GraphIndex target_dfs = node_to_dfs[target];
      if (target_dfs == 0) {
        continue;
      }
      if (predecessor_counts[target_dfs] == std::numeric_limits<GraphIndex>::max()) {
        error = "Heap snapshot predecessor count exceeds the native dominator format";
        return false;
      }
      ++predecessor_counts[target_dfs];
    }
  }

  std::vector<GraphIndex> predecessor_offsets(static_cast<std::size_t>(reachable) + 2, 0);
  for (GraphIndex dfs_number = 1; dfs_number <= reachable; ++dfs_number) {
    const std::uint64_t next = static_cast<std::uint64_t>(predecessor_offsets[dfs_number]) +
                               predecessor_counts[dfs_number];
    if (next >= std::numeric_limits<GraphIndex>::max()) {
      error = "Heap snapshot predecessor index exceeds the native dominator format";
      return false;
    }
    predecessor_offsets[static_cast<std::size_t>(dfs_number) + 1] = static_cast<GraphIndex>(next);
  }
  std::vector<GraphIndex> predecessors(predecessor_offsets[static_cast<std::size_t>(reachable) + 1],
                                       0);
  predecessor_counts = predecessor_offsets;
  for (GraphIndex dfs_number = 1; dfs_number <= reachable; ++dfs_number) {
    const GraphIndex node = vertex[dfs_number];
    const DfsFrame frame = MakeDfsFrame(data, layout, edge_starts, node);
    for (std::size_t edge = frame.next_edge; edge < frame.end_edge; ++edge) {
      GraphIndex target = 0;
      if (!EdgeTarget(data, layout, edge, target)) {
        continue;
      }
      const GraphIndex target_dfs = node_to_dfs[target];
      if (target_dfs != 0) {
        predecessors[predecessor_counts[target_dfs]++] = dfs_number;
      }
    }
  }
  std::vector<GraphIndex>().swap(predecessor_counts);
  std::vector<GraphIndex>().swap(edge_starts);
  std::vector<std::uint64_t>().swap(data.edges);
  std::vector<std::string>().swap(data.edge_types);

  const std::size_t dominator_size = static_cast<std::size_t>(reachable) + 1;
  std::vector<GraphIndex> semi(dominator_size, 0);
  std::vector<GraphIndex> immediate_dominator(dominator_size, 0);
  std::vector<GraphIndex> ancestor(dominator_size, 0);
  std::vector<GraphIndex> label(dominator_size, 0);
  std::vector<GraphIndex> bucket_head(dominator_size, 0);
  std::vector<GraphIndex> bucket_next(dominator_size, 0);
  for (GraphIndex dfs_number = 1; dfs_number <= reachable; ++dfs_number) {
    semi[dfs_number] = dfs_number;
    label[dfs_number] = dfs_number;
  }
  std::vector<GraphIndex> compression_path;
  compression_path.reserve(128);
  const auto evaluate = [&](const GraphIndex node) {
    if (ancestor[node] == 0) {
      return label[node];
    }
    compression_path.clear();
    GraphIndex current = node;
    while (ancestor[current] != 0 && ancestor[ancestor[current]] != 0) {
      compression_path.push_back(current);
      current = ancestor[current];
    }
    for (auto iterator = compression_path.rbegin(); iterator != compression_path.rend();
         ++iterator) {
      const GraphIndex item = *iterator;
      const GraphIndex item_ancestor = ancestor[item];
      if (semi[label[item_ancestor]] < semi[label[item]]) {
        label[item] = label[item_ancestor];
      }
      ancestor[item] = ancestor[item_ancestor];
    }
    return label[node];
  };

  for (GraphIndex current = reachable; current > 1; --current) {
    const GraphIndex first_predecessor = predecessor_offsets[current];
    const GraphIndex end_predecessor = predecessor_offsets[static_cast<std::size_t>(current) + 1];
    for (GraphIndex position = first_predecessor; position < end_predecessor; ++position) {
      const GraphIndex evaluated = evaluate(predecessors[position]);
      semi[current] = std::min(semi[current], semi[evaluated]);
    }
    bucket_next[current] = bucket_head[semi[current]];
    bucket_head[semi[current]] = current;
    ancestor[current] = parent[current];
    GraphIndex bucket_item = bucket_head[parent[current]];
    while (bucket_item != 0) {
      const GraphIndex next = bucket_next[bucket_item];
      const GraphIndex evaluated = evaluate(bucket_item);
      immediate_dominator[bucket_item] =
          semi[evaluated] < semi[bucket_item] ? evaluated : parent[current];
      bucket_item = next;
    }
    bucket_head[parent[current]] = 0;
  }
  for (GraphIndex current = 2; current <= reachable; ++current) {
    if (immediate_dominator[current] != semi[current]) {
      immediate_dominator[current] = immediate_dominator[immediate_dominator[current]];
    }
  }
  immediate_dominator[1] = 1;

  std::vector<GraphIndex>().swap(parent);
  std::vector<GraphIndex>().swap(predecessor_offsets);
  std::vector<GraphIndex>().swap(predecessors);
  std::vector<GraphIndex>().swap(semi);
  std::vector<GraphIndex>().swap(ancestor);
  std::vector<GraphIndex>().swap(label);
  std::vector<GraphIndex>().swap(bucket_head);
  std::vector<GraphIndex>().swap(bucket_next);
  std::vector<GraphIndex>().swap(compression_path);

  std::vector<std::uint64_t> retained_sizes(layout.stored_nodes, 0);
  for (std::size_t ordinal = 0; ordinal < layout.stored_nodes; ++ordinal) {
    const std::uint64_t self_size =
        data.nodes[ordinal * layout.node_width + layout.node_size_field];
    retained_sizes[ordinal] = self_size;
    summary.total_self_size =
        SaturatingAdd(summary.total_self_size, self_size, summary.size_saturated);
  }
  for (GraphIndex current = reachable; current > 1; --current) {
    const GraphIndex node = vertex[current];
    const GraphIndex dominator_node = vertex[immediate_dominator[current]];
    retained_sizes[dominator_node] =
        SaturatingAdd(retained_sizes[dominator_node], retained_sizes[node], summary.size_saturated);
  }
  std::vector<GraphIndex>().swap(vertex);
  std::vector<GraphIndex>().swap(immediate_dominator);

  summary.nodes.reserve(layout.stored_nodes);
  for (std::size_t ordinal = 0; ordinal < layout.stored_nodes; ++ordinal) {
    const std::size_t offset = ordinal * layout.node_width;
    const std::uint64_t raw_name = data.nodes[offset + layout.node_name_field];
    const std::uint64_t raw_type = data.nodes[offset + layout.node_type_field];
    SnapshotNodeSummary node;
    node.node_id = data.nodes[offset + layout.node_id_field];
    node.self_size = data.nodes[offset + layout.node_size_field];
    node.retained_size = retained_sizes[ordinal];
    node.name_index = raw_name < std::numeric_limits<GraphIndex>::max()
                          ? static_cast<GraphIndex>(raw_name)
                          : kNoGraphIndex;
    node.type_index = raw_type < std::numeric_limits<std::uint16_t>::max()
                          ? static_cast<std::uint16_t>(raw_type)
                          : std::numeric_limits<std::uint16_t>::max();
    if (node_to_dfs[ordinal] != 0) {
      node.flags |= kSnapshotNodeReachable;
    }
    if (ordinal == 0) {
      node.flags |= kSnapshotNodeRoot;
    }
    summary.nodes.push_back(node);
  }
  std::sort(summary.nodes.begin(), summary.nodes.end(),
            [](const SnapshotNodeSummary& left, const SnapshotNodeSummary& right) {
              return left.node_id < right.node_id;
            });
  if (std::adjacent_find(summary.nodes.begin(), summary.nodes.end(),
                         [](const SnapshotNodeSummary& left, const SnapshotNodeSummary& right) {
                           return left.node_id == right.node_id;
                         }) != summary.nodes.end()) {
    error = "Heap snapshot node identifiers are not unique";
    return false;
  }
  summary.strings = std::move(data.strings);
  summary.node_types = std::move(data.node_types);
  return true;
}

}  // namespace heap_snapshot_detail
}  // namespace reb
