#include "reb/heap_snapshot.hpp"

#include <algorithm>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <limits>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "heap_snapshot_internal.hpp"

namespace reb {
namespace heap_snapshot_detail {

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

}  // namespace heap_snapshot_detail

namespace {

using heap_snapshot_detail::BoundedText;
using heap_snapshot_detail::BuildEdgeStarts;
using heap_snapshot_detail::EdgeTarget;
using heap_snapshot_detail::EdgeTypeAt;
using heap_snapshot_detail::GraphIndex;
using heap_snapshot_detail::kInitialBfsQueueReserve;
using heap_snapshot_detail::kNoGraphIndex;
using heap_snapshot_detail::LoadSnapshot;
using heap_snapshot_detail::SnapshotData;
using heap_snapshot_detail::SnapshotLayout;
using heap_snapshot_detail::SnapshotStats;

std::string_view StringAt(const SnapshotData& data, const std::uint64_t index) noexcept {
  if (index >= data.strings.size()) {
    return {};
  }
  return data.strings[static_cast<std::size_t>(index)];
}

std::string_view NodeTypeAt(const SnapshotData& data,
                            const std::size_t node_offset,
                            const std::size_t type_field) noexcept {
  const std::uint64_t type_index = data.nodes[node_offset + type_field];
  if (type_index >= data.node_types.size()) {
    return "unknown";
  }
  return data.node_types[static_cast<std::size_t>(type_index)];
}

char AsciiFold(const char character) noexcept {
  return character >= 'A' && character <= 'Z' ? static_cast<char>(character - 'A' + 'a')
                                              : character;
}

bool ContainsText(const std::string_view haystack,
                  const std::string_view needle,
                  const bool case_sensitive) noexcept {
  if (case_sensitive) {
    return haystack.find(needle) != std::string_view::npos;
  }
  return std::search(haystack.begin(), haystack.end(), needle.begin(), needle.end(),
                     [](const char left, const char right) { return AsciiFold(left) == right; }) !=
         haystack.end();
}

std::string EdgeName(const SnapshotData& data,
                     const std::size_t edge_offset,
                     const std::size_t edge_type_field,
                     const std::size_t edge_name_field) {
  const std::string_view type = EdgeTypeAt(data, edge_offset, edge_type_field);
  const std::uint64_t name_or_index = data.edges[edge_offset + edge_name_field];
  if (type == "element" || type == "hidden") {
    return "[" + std::to_string(name_or_index) + "]";
  }
  const std::string_view name = StringAt(data, name_or_index);
  return name.empty() ? std::string(type) : BoundedText(name, 128);
}

bool ValidateEdgeCounts(const SnapshotData& data,
                        const SnapshotLayout& layout,
                        std::string& error) {
  std::uint64_t edge_count = 0;
  for (std::size_t ordinal = 0; ordinal < layout.stored_nodes; ++ordinal) {
    const std::uint64_t count =
        data.nodes[ordinal * layout.node_width + layout.node_edge_count_field];
    if (count > std::numeric_limits<std::uint64_t>::max() - edge_count) {
      error = "Heap snapshot edge counts overflow the native index";
      return false;
    }
    edge_count += count;
  }
  if (!data.edge_values_truncated && edge_count != layout.stored_edges) {
    error = "Heap snapshot node edge counts do not match its edge array";
    return false;
  }
  return true;
}

bool MatchesSearchScope(const bool reachable, const HeapSnapshotSearchScope scope) noexcept {
  return scope == HeapSnapshotSearchScope::kAll ||
         (scope == HeapSnapshotSearchScope::kReachable && reachable) ||
         (scope == HeapSnapshotSearchScope::kUnreachable && !reachable);
}

std::uint8_t IncomingReferencePriority(const std::string_view edge_type) noexcept {
  if (edge_type == "internal" || edge_type == "hidden") {
    return 0;
  }
  if (edge_type == "weak") {
    return 1;
  }
  if (edge_type == "context" || edge_type == "shortcut") {
    return 2;
  }
  return 3;
}

struct IncomingReferenceCandidate final {
  std::uint64_t source_node_id = 0;
  GraphIndex source_node = 0;
  GraphIndex edge = 0;
  std::uint8_t priority = 0;
};

bool BetterIncomingReferenceCandidate(const IncomingReferenceCandidate& left,
                                      const IncomingReferenceCandidate& right) noexcept {
  if (left.priority != right.priority) {
    return left.priority < right.priority;
  }
  if (left.source_node_id != right.source_node_id) {
    return left.source_node_id < right.source_node_id;
  }
  return left.edge < right.edge;
}

void KeepTopIncomingReference(const IncomingReferenceCandidate candidate,
                              std::vector<IncomingReferenceCandidate>& references) {
  if (references.size() < kHeapSnapshotMaxIncomingReferences) {
    references.push_back(candidate);
    if (references.size() == kHeapSnapshotMaxIncomingReferences) {
      std::make_heap(references.begin(), references.end(), BetterIncomingReferenceCandidate);
    }
    return;
  }
  if (!BetterIncomingReferenceCandidate(candidate, references.front())) {
    return;
  }
  std::pop_heap(references.begin(), references.end(), BetterIncomingReferenceCandidate);
  references.back() = candidate;
  std::push_heap(references.begin(), references.end(), BetterIncomingReferenceCandidate);
}

}  // namespace

bool SearchV8HeapSnapshot(const std::filesystem::path& snapshot_path,
                          const std::string_view query,
                          const bool case_sensitive,
                          const HeapSnapshotSearchScope scope,
                          const std::size_t requested_result_limit,
                          HeapSnapshotSearchResult& result,
                          std::string& error) {
  const auto started = std::chrono::steady_clock::now();
  result = {};
  result.result_limit = std::min(requested_result_limit, kHeapSnapshotMaxResults);
  result.reference_limit = kHeapSnapshotMaxIncomingReferences;
  result.scope = scope;
  error.clear();
  if (query.empty() || query.size() > 512 || result.result_limit == 0 ||
      (scope != HeapSnapshotSearchScope::kAll && scope != HeapSnapshotSearchScope::kReachable &&
       scope != HeapSnapshotSearchScope::kUnreachable)) {
    error = "Heap snapshot query or result limit is invalid";
    return false;
  }
  SnapshotData data;
  SnapshotLayout layout;
  SnapshotStats stats;
  if (!LoadSnapshot(snapshot_path, data, layout, stats, error)) {
    return false;
  }
  const std::size_t node_width = layout.node_width;
  const std::size_t edge_width = layout.edge_width;
  const std::size_t node_type_field = layout.node_type_field;
  const std::size_t node_name_field = layout.node_name_field;
  const std::size_t node_id_field = layout.node_id_field;
  const std::size_t node_size_field = layout.node_size_field;
  const std::size_t node_edge_count_field = layout.node_edge_count_field;
  const std::size_t edge_type_field = layout.edge_type_field;
  const std::size_t edge_name_field = layout.edge_name_field;
  const std::size_t edge_target_field = layout.edge_target_field;
  const std::size_t stored_nodes = layout.stored_nodes;
  const std::size_t stored_edges = layout.stored_edges;
  result.file_bytes = stats.file_bytes;
  result.total_nodes = stats.total_nodes;
  result.total_edges = stats.total_edges;
  result.indexed_edges = stored_edges;
  result.total_strings = stats.total_strings;
  result.node_limit_reached = stats.node_limit_reached;
  result.edge_limit_reached = stats.edge_limit_reached;
  result.string_limit_reached = stats.string_limit_reached;

  if (stored_nodes >= std::numeric_limits<GraphIndex>::max() ||
      stored_edges >= std::numeric_limits<GraphIndex>::max()) {
    error = "Heap snapshot exceeds the native reference index";
    return false;
  }

  std::vector<GraphIndex> edge_starts;
  std::vector<GraphIndex> parents(stored_nodes, kNoGraphIndex);
  std::vector<GraphIndex> parent_edges(stored_nodes, kNoGraphIndex);
  if (stored_nodes > 0) {
    if (!BuildEdgeStarts(data, layout, edge_starts, error)) {
      return false;
    }
    parents[0] = 0;
    std::vector<GraphIndex> pending;
    pending.reserve(std::min(stored_nodes, kInitialBfsQueueReserve));
    pending.push_back(0);
    for (std::size_t pending_index = 0; pending_index < pending.size(); ++pending_index) {
      const GraphIndex source = pending[pending_index];
      const std::size_t first_edge = edge_starts[source];
      const std::uint64_t count_value =
          data.nodes[static_cast<std::size_t>(source) * node_width + node_edge_count_field];
      const std::size_t end_edge =
          std::min(stored_edges, first_edge + static_cast<std::size_t>(count_value));
      for (std::size_t edge_ordinal = first_edge; edge_ordinal < end_edge; ++edge_ordinal) {
        GraphIndex target = 0;
        if (!EdgeTarget(data, layout, edge_ordinal, target) || parents[target] != kNoGraphIndex) {
          continue;
        }
        parents[target] = source;
        parent_edges[target] = static_cast<GraphIndex>(edge_ordinal);
        pending.push_back(target);
      }
    }
    result.reachable_nodes = pending.size();
  }

  std::string folded_query(query);
  if (!case_sensitive) {
    std::transform(folded_query.begin(), folded_query.end(), folded_query.begin(), AsciiFold);
  }
  const std::string_view search_query = case_sensitive ? query : std::string_view(folded_query);

  std::vector<GraphIndex> match_nodes;
  match_nodes.reserve(result.result_limit);
  for (std::size_t ordinal = 0; ordinal < stored_nodes; ++ordinal) {
    const std::size_t offset = ordinal * node_width;
    ++result.analyzed_nodes;
    const bool reachable = parents[ordinal] != kNoGraphIndex;
    if (!MatchesSearchScope(reachable, scope)) {
      continue;
    }
    const std::string_view name = StringAt(data, data.nodes[offset + node_name_field]);
    if (!ContainsText(name, search_query, case_sensitive)) {
      continue;
    }
    ++result.matched_nodes;
    if (result.matches.size() >= result.result_limit) {
      continue;
    }
    HeapSnapshotMatch match;
    match.node_id = data.nodes[offset + node_id_field];
    match.self_size = data.nodes[offset + node_size_field];
    match.node_type = BoundedText(NodeTypeAt(data, offset, node_type_field), 64);
    match.node_name = BoundedText(name);
    match.reachable = reachable;
    result.matches.push_back(std::move(match));
    match_nodes.push_back(static_cast<GraphIndex>(ordinal));
  }
  result.result_limit_reached = result.matched_nodes > result.result_limit;

  if (!match_nodes.empty()) {
    for (std::size_t match_index = 0; match_index < match_nodes.size(); ++match_index) {
      const GraphIndex target = match_nodes[match_index];
      auto& match = result.matches[match_index];
      if (!match.reachable) {
        continue;
      }
      std::vector<HeapSnapshotRetainingStep> reverse_path;
      GraphIndex current = target;
      while (current != 0 && reverse_path.size() < kHeapSnapshotMaxRetainingDepth) {
        const GraphIndex edge_ordinal = parent_edges[current];
        if (edge_ordinal == kNoGraphIndex || edge_ordinal >= stored_edges) {
          break;
        }
        const std::size_t node_offset = static_cast<std::size_t>(current) * node_width;
        const std::size_t edge_offset = static_cast<std::size_t>(edge_ordinal) * edge_width;
        reverse_path.push_back({
            BoundedText(EdgeTypeAt(data, edge_offset, edge_type_field), 32),
            EdgeName(data, edge_offset, edge_type_field, edge_name_field),
            BoundedText(NodeTypeAt(data, node_offset, node_type_field), 64),
            BoundedText(StringAt(data, data.nodes[node_offset + node_name_field])),
        });
        current = parents[current];
      }
      match.retaining_path_complete = current == 0;
      if (!match.retaining_path_complete) {
        result.retaining_paths_partial = true;
      }
      std::reverse(reverse_path.begin(), reverse_path.end());
      match.retaining_path = std::move(reverse_path);
    }

    constexpr std::uint8_t kNoMatch = std::numeric_limits<std::uint8_t>::max();
    std::vector<std::uint8_t> match_lookup(stored_nodes, kNoMatch);
    for (std::size_t index = 0; index < match_nodes.size(); ++index) {
      match_lookup[match_nodes[index]] = static_cast<std::uint8_t>(index);
    }
    std::vector<std::vector<IncomingReferenceCandidate>> reference_candidates(match_nodes.size());
    for (auto& references : reference_candidates) {
      references.reserve(kHeapSnapshotMaxIncomingReferences);
    }
    for (std::size_t source = 0; source < stored_nodes; ++source) {
      const std::size_t first_edge = edge_starts[source];
      const std::uint64_t count_value = data.nodes[source * node_width + node_edge_count_field];
      const std::size_t end_edge =
          std::min(stored_edges, first_edge + static_cast<std::size_t>(count_value));
      const std::uint64_t source_node_id = data.nodes[source * node_width + node_id_field];
      for (std::size_t edge_ordinal = first_edge; edge_ordinal < end_edge; ++edge_ordinal) {
        const std::size_t edge_offset = edge_ordinal * edge_width;
        const std::uint64_t raw_target = data.edges[edge_offset + edge_target_field];
        if (raw_target % node_width != 0) {
          continue;
        }
        const std::uint64_t target_value = raw_target / node_width;
        if (target_value >= stored_nodes) {
          continue;
        }
        const std::uint8_t match_index = match_lookup[static_cast<std::size_t>(target_value)];
        if (match_index == kNoMatch) {
          continue;
        }
        auto& match = result.matches[match_index];
        ++match.incoming_reference_count;
        KeepTopIncomingReference(
            {source_node_id, static_cast<GraphIndex>(source), static_cast<GraphIndex>(edge_ordinal),
             IncomingReferencePriority(EdgeTypeAt(data, edge_offset, edge_type_field))},
            reference_candidates[match_index]);
      }
    }
    std::vector<std::uint8_t>().swap(match_lookup);

    for (std::size_t match_index = 0; match_index < match_nodes.size(); ++match_index) {
      auto& candidates = reference_candidates[match_index];
      std::sort(candidates.begin(), candidates.end(), BetterIncomingReferenceCandidate);
      auto& match = result.matches[match_index];
      match.incoming_reference_limit_reached = match.incoming_reference_count > candidates.size();
      match.incoming_references.reserve(candidates.size());
      for (const IncomingReferenceCandidate& candidate : candidates) {
        const std::size_t source_offset =
            static_cast<std::size_t>(candidate.source_node) * node_width;
        const std::size_t edge_offset = static_cast<std::size_t>(candidate.edge) * edge_width;
        match.incoming_references.push_back({
            candidate.source_node_id,
            BoundedText(EdgeTypeAt(data, edge_offset, edge_type_field), 32),
            EdgeName(data, edge_offset, edge_type_field, edge_name_field),
            BoundedText(NodeTypeAt(data, source_offset, node_type_field), 64),
            BoundedText(StringAt(data, data.nodes[source_offset + node_name_field])),
        });
      }
    }
  }

  result.duration_ms =
      static_cast<std::uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                                     std::chrono::steady_clock::now() - started)
                                     .count());
  return true;
}

bool ProbeV8HeapSnapshot(const std::filesystem::path& snapshot_path,
                         const std::string_view query,
                         const bool case_sensitive,
                         const HeapSnapshotSearchScope scope,
                         HeapSnapshotProbeResult& result,
                         std::string& error) {
  const auto started = std::chrono::steady_clock::now();
  result = {};
  result.scope = scope;
  error.clear();
  if (query.empty() || query.size() > 512 ||
      (scope != HeapSnapshotSearchScope::kAll && scope != HeapSnapshotSearchScope::kReachable &&
       scope != HeapSnapshotSearchScope::kUnreachable)) {
    error = "Heap snapshot probe query or scope is invalid";
    return false;
  }

  SnapshotData data;
  SnapshotLayout layout;
  SnapshotStats stats;
  if (!LoadSnapshot(snapshot_path, data, layout, stats, error)) {
    return false;
  }
  if (layout.stored_nodes >= std::numeric_limits<GraphIndex>::max() ||
      layout.stored_edges >= std::numeric_limits<GraphIndex>::max()) {
    error = "Heap snapshot exceeds the native reference index";
    return false;
  }
  if (!ValidateEdgeCounts(data, layout, error)) {
    return false;
  }

  result.file_bytes = stats.file_bytes;
  result.total_nodes = stats.total_nodes;
  result.total_edges = stats.total_edges;
  result.total_strings = stats.total_strings;
  result.node_limit_reached = stats.node_limit_reached;
  result.edge_limit_reached = stats.edge_limit_reached;
  result.string_limit_reached = stats.string_limit_reached;

  std::vector<std::uint8_t> reachable;
  if (scope != HeapSnapshotSearchScope::kAll) {
    result.reachability_indexed = true;
    result.indexed_edges = layout.stored_edges;
  }
  if (scope != HeapSnapshotSearchScope::kAll && layout.stored_nodes > 0) {
    std::vector<GraphIndex> edge_starts;
    if (!BuildEdgeStarts(data, layout, edge_starts, error)) {
      return false;
    }
    reachable.assign(layout.stored_nodes, 0);
    reachable[0] = 1;
    std::vector<GraphIndex> pending;
    pending.reserve(std::min(layout.stored_nodes, kInitialBfsQueueReserve));
    pending.push_back(0);
    for (std::size_t pending_index = 0; pending_index < pending.size(); ++pending_index) {
      const GraphIndex source = pending[pending_index];
      const std::size_t first_edge = edge_starts[source];
      const std::uint64_t count_value =
          data.nodes[static_cast<std::size_t>(source) * layout.node_width +
                     layout.node_edge_count_field];
      const std::size_t end_edge =
          std::min(layout.stored_edges, first_edge + static_cast<std::size_t>(count_value));
      for (std::size_t edge_ordinal = first_edge; edge_ordinal < end_edge; ++edge_ordinal) {
        GraphIndex target = 0;
        if (!EdgeTarget(data, layout, edge_ordinal, target) || reachable[target] != 0) {
          continue;
        }
        reachable[target] = 1;
        pending.push_back(target);
      }
    }
    result.reachable_nodes = pending.size();
  }

  std::string folded_query(query);
  if (!case_sensitive) {
    std::transform(folded_query.begin(), folded_query.end(), folded_query.begin(), AsciiFold);
  }
  const std::string_view search_query = case_sensitive ? query : std::string_view(folded_query);
  for (std::size_t ordinal = 0; ordinal < layout.stored_nodes; ++ordinal) {
    ++result.analyzed_nodes;
    const bool node_reachable = !reachable.empty() && reachable[ordinal] != 0;
    if (!MatchesSearchScope(node_reachable, scope)) {
      continue;
    }
    const std::size_t offset = ordinal * layout.node_width;
    const std::string_view name = StringAt(data, data.nodes[offset + layout.node_name_field]);
    if (!ContainsText(name, search_query, case_sensitive)) {
      continue;
    }
    result.match_found = true;
    result.match.node_id = data.nodes[offset + layout.node_id_field];
    result.match.self_size = data.nodes[offset + layout.node_size_field];
    result.match.node_type = BoundedText(NodeTypeAt(data, offset, layout.node_type_field), 64);
    result.match.node_name = BoundedText(name);
    break;
  }

  result.duration_ms =
      static_cast<std::uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                                     std::chrono::steady_clock::now() - started)
                                     .count());
  return true;
}

}  // namespace reb
