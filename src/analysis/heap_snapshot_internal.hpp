// Snapshot model shared by the heap snapshot loader, graph summary, search
// and diff sources. Only the heap snapshot implementation includes it.
#ifndef REB_ANALYSIS_HEAP_SNAPSHOT_INTERNAL_HPP_
#define REB_ANALYSIS_HEAP_SNAPSHOT_INTERNAL_HPP_

#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <limits>
#include <string>
#include <string_view>
#include <vector>

namespace reb {
namespace heap_snapshot_detail {

inline constexpr std::size_t kInitialBfsQueueReserve = 64U * 1024U;
inline constexpr std::size_t kNoNode = std::numeric_limits<std::size_t>::max();

struct SnapshotData final {
  std::uint64_t declared_nodes = 0;
  std::uint64_t declared_edges = 0;
  std::vector<std::string> node_fields;
  std::vector<std::string> node_types;
  std::vector<std::string> edge_fields;
  std::vector<std::string> edge_types;
  std::vector<std::uint64_t> nodes;
  std::vector<std::uint64_t> edges;
  std::vector<std::string> strings;
  std::size_t node_values_seen = 0;
  std::size_t edge_values_seen = 0;
  std::size_t strings_seen = 0;
  std::size_t stored_string_bytes = 0;
  bool node_values_truncated = false;
  bool edge_values_truncated = false;
  bool strings_truncated = false;
};

struct SnapshotLayout final {
  std::size_t node_width = 0;
  std::size_t edge_width = 0;
  std::size_t node_type_field = kNoNode;
  std::size_t node_name_field = kNoNode;
  std::size_t node_id_field = kNoNode;
  std::size_t node_size_field = kNoNode;
  std::size_t node_edge_count_field = kNoNode;
  std::size_t edge_type_field = kNoNode;
  std::size_t edge_name_field = kNoNode;
  std::size_t edge_target_field = kNoNode;
  std::size_t stored_nodes = 0;
  std::size_t stored_edges = 0;
};

struct SnapshotStats final {
  std::uint64_t file_bytes = 0;
  std::uint64_t total_nodes = 0;
  std::uint64_t total_edges = 0;
  std::uint64_t total_strings = 0;
  bool node_limit_reached = false;
  bool edge_limit_reached = false;
  bool string_limit_reached = false;
};

using GraphIndex = std::uint32_t;
inline constexpr GraphIndex kNoGraphIndex = std::numeric_limits<GraphIndex>::max();

struct SnapshotNodeSummary final {
  std::uint64_t node_id = 0;
  std::uint64_t self_size = 0;
  std::uint64_t retained_size = 0;
  GraphIndex name_index = kNoGraphIndex;
  std::uint16_t type_index = std::numeric_limits<std::uint16_t>::max();
  std::uint8_t flags = 0;
};

static_assert(sizeof(SnapshotNodeSummary) == 32);

inline constexpr std::uint8_t kSnapshotNodeReachable = 1U << 0U;
inline constexpr std::uint8_t kSnapshotNodeRoot = 1U << 1U;

struct SnapshotSummary final {
  SnapshotStats stats;
  std::uint64_t reachable_nodes = 0;
  std::uint64_t total_self_size = 0;
  bool size_saturated = false;
  std::vector<std::string> strings;
  std::vector<std::string> node_types;
  std::vector<SnapshotNodeSummary> nodes;
};

bool LoadSnapshot(const std::filesystem::path& snapshot_path,
                  SnapshotData& data,
                  SnapshotLayout& layout,
                  SnapshotStats& stats,
                  std::string& error);

std::string BoundedText(std::string_view value, std::size_t limit = 256);

// The edge readers run once per edge in search, probe and the dominator pass,
// so they are defined here, where every one of those sources can inline them.
inline std::string_view EdgeTypeAt(const SnapshotData& data,
                                   const std::size_t edge_offset,
                                   const std::size_t edge_type_field) noexcept {
  const std::uint64_t type_index = data.edges[edge_offset + edge_type_field];
  return type_index < data.edge_types.size()
             ? std::string_view(data.edge_types[static_cast<std::size_t>(type_index)])
             : std::string_view("unknown");
}

inline bool IsWeakEdge(const SnapshotData& data,
                       const std::size_t edge_offset,
                       const std::size_t edge_type_field) noexcept {
  return EdgeTypeAt(data, edge_offset, edge_type_field) == "weak";
}

bool BuildEdgeStarts(const SnapshotData& data,
                     const SnapshotLayout& layout,
                     std::vector<GraphIndex>& edge_starts,
                     std::string& error);

inline bool EdgeTarget(const SnapshotData& data,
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

std::uint64_t SaturatingAdd(std::uint64_t left, std::uint64_t right, bool& saturated) noexcept;

bool BuildSnapshotSummary(const std::filesystem::path& snapshot_path,
                          SnapshotSummary& summary,
                          std::string& error);

}  // namespace heap_snapshot_detail
}  // namespace reb

#endif  // REB_ANALYSIS_HEAP_SNAPSHOT_INTERNAL_HPP_
