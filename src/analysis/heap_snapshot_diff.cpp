#include "reb/heap_snapshot.hpp"

#include <algorithm>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <limits>
#include <string>
#include <string_view>
#include <unordered_map>
#include <utility>
#include <vector>

#include "heap_snapshot_internal.hpp"

namespace reb {
namespace {

using heap_snapshot_detail::BoundedText;
using heap_snapshot_detail::BuildSnapshotSummary;
using heap_snapshot_detail::kSnapshotNodeReachable;
using heap_snapshot_detail::kSnapshotNodeRoot;
using heap_snapshot_detail::SaturatingAdd;
using heap_snapshot_detail::SnapshotNodeSummary;
using heap_snapshot_detail::SnapshotSummary;

bool IsReachable(const SnapshotNodeSummary& node) noexcept {
  return (node.flags & kSnapshotNodeReachable) != 0;
}

bool IsRoot(const SnapshotNodeSummary& node) noexcept {
  return (node.flags & kSnapshotNodeRoot) != 0;
}

std::int64_t SaturatingDelta(const std::uint64_t current,
                             const std::uint64_t baseline,
                             bool& saturated) noexcept {
  if (current >= baseline) {
    const std::uint64_t delta = current - baseline;
    if (delta > static_cast<std::uint64_t>(std::numeric_limits<std::int64_t>::max())) {
      saturated = true;
      return std::numeric_limits<std::int64_t>::max();
    }
    return static_cast<std::int64_t>(delta);
  }
  const std::uint64_t delta = baseline - current;
  constexpr std::uint64_t kNegativeLimit =
      static_cast<std::uint64_t>(std::numeric_limits<std::int64_t>::max()) + 1U;
  if (delta > kNegativeLimit) {
    saturated = true;
    return std::numeric_limits<std::int64_t>::min();
  }
  if (delta == kNegativeLimit) {
    return std::numeric_limits<std::int64_t>::min();
  }
  return -static_cast<std::int64_t>(delta);
}

std::uint64_t DeltaMagnitude(const std::int64_t delta) noexcept {
  if (delta >= 0) {
    return static_cast<std::uint64_t>(delta);
  }
  return static_cast<std::uint64_t>(-(delta + 1)) + 1U;
}

std::string_view SummaryName(const SnapshotSummary& summary,
                             const SnapshotNodeSummary& node) noexcept {
  if (node.name_index >= summary.strings.size()) {
    return {};
  }
  return summary.strings[node.name_index];
}

std::string_view SummaryType(const SnapshotSummary& summary,
                             const SnapshotNodeSummary& node) noexcept {
  if (node.type_index >= summary.node_types.size()) {
    return "unknown";
  }
  return summary.node_types[node.type_index];
}

struct DiffAccumulator final {
  std::uint64_t baseline_count = 0;
  std::uint64_t current_count = 0;
  std::uint64_t baseline_self_size = 0;
  std::uint64_t current_self_size = 0;
};

struct DiffSignatureView final {
  std::string_view node_type;
  std::string_view node_name;
};

struct DiffSignature final {
  std::string node_type;
  std::string node_name;
};

std::size_t HashBoundedText(const std::string_view text, const std::size_t maximum_bytes) noexcept {
  constexpr std::size_t kFnvOffset =
      sizeof(std::size_t) == 8 ? 1469598103934665603ULL : 2166136261U;
  constexpr std::size_t kFnvPrime = sizeof(std::size_t) == 8 ? 1099511628211ULL : 16777619U;
  std::size_t hash = kFnvOffset;
  const bool truncated = text.size() > maximum_bytes;
  const std::size_t prefix_size = truncated ? maximum_bytes - 3 : text.size();
  for (std::size_t index = 0; index < prefix_size; ++index) {
    hash ^= static_cast<unsigned char>(text[index]);
    hash *= kFnvPrime;
  }
  if (truncated) {
    for (int index = 0; index < 3; ++index) {
      hash ^= static_cast<unsigned char>('.');
      hash *= kFnvPrime;
    }
  }
  return hash;
}

bool EqualsBoundedText(const std::string_view stored,
                       const std::string_view input,
                       const std::size_t maximum_bytes) noexcept {
  if (input.size() <= maximum_bytes) {
    return stored == input;
  }
  return stored.size() == maximum_bytes && stored.ends_with("...") &&
         stored.compare(0, maximum_bytes - 3, input.data(), maximum_bytes - 3) == 0;
}

struct DiffSignatureHash final {
  using is_transparent = void;

  std::size_t operator()(const DiffSignature& signature) const noexcept {
    return Hash({signature.node_type, signature.node_name});
  }

  std::size_t operator()(const DiffSignatureView signature) const noexcept {
    return Hash(signature);
  }

 private:
  static std::size_t Hash(const DiffSignatureView signature) noexcept {
    const std::size_t type_hash = HashBoundedText(signature.node_type, 64);
    const std::size_t name_hash = HashBoundedText(signature.node_name, 256);
    return type_hash ^ (name_hash + 0x9e3779b9U + (type_hash << 6U) + (type_hash >> 2U));
  }
};

struct DiffSignatureEqual final {
  using is_transparent = void;

  bool operator()(const DiffSignature& left, const DiffSignature& right) const noexcept {
    return left.node_type == right.node_type && left.node_name == right.node_name;
  }

  bool operator()(const DiffSignature& left, const DiffSignatureView right) const noexcept {
    return Equals(left, right);
  }

  bool operator()(const DiffSignatureView left, const DiffSignature& right) const noexcept {
    return Equals(right, left);
  }

 private:
  static bool Equals(const DiffSignature& stored, const DiffSignatureView input) noexcept {
    return EqualsBoundedText(stored.node_type, input.node_type, 64) &&
           EqualsBoundedText(stored.node_name, input.node_name, 256);
  }
};

void AccumulateSignatures(
    const SnapshotSummary& summary,
    const bool baseline,
    std::unordered_map<DiffSignature, std::size_t, DiffSignatureHash, DiffSignatureEqual>&
        signature_index,
    std::vector<const DiffSignature*>& signature_keys,
    std::vector<DiffAccumulator>& accumulators,
    bool& aggregation_limit_reached,
    bool& size_saturated) {
  for (const auto& node : summary.nodes) {
    const DiffSignatureView signature{SummaryType(summary, node), SummaryName(summary, node)};
    auto iterator = signature_index.find(signature);
    if (iterator == signature_index.end()) {
      if (accumulators.size() >= kHeapSnapshotMaxDiffSignatures) {
        aggregation_limit_reached = true;
        continue;
      }
      const std::size_t index = accumulators.size();
      const auto inserted = signature_index.emplace(
          DiffSignature{BoundedText(signature.node_type, 64), BoundedText(signature.node_name)},
          index);
      iterator = inserted.first;
      signature_keys.push_back(&iterator->first);
      accumulators.emplace_back();
    }
    DiffAccumulator& accumulator = accumulators[iterator->second];
    if (baseline) {
      ++accumulator.baseline_count;
      accumulator.baseline_self_size =
          SaturatingAdd(accumulator.baseline_self_size, node.self_size, size_saturated);
    } else {
      ++accumulator.current_count;
      accumulator.current_self_size =
          SaturatingAdd(accumulator.current_self_size, node.self_size, size_saturated);
    }
  }
}

bool BetterDominatorChange(const HeapSnapshotDominatorChange& left,
                           const HeapSnapshotDominatorChange& right) noexcept {
  const std::uint64_t left_magnitude = DeltaMagnitude(left.retained_size_delta);
  const std::uint64_t right_magnitude = DeltaMagnitude(right.retained_size_delta);
  if (left_magnitude != right_magnitude) {
    return left_magnitude > right_magnitude;
  }
  return left.node_id < right.node_id;
}

bool BetterDominatorCandidate(const std::uint64_t node_id,
                              const std::int64_t retained_size_delta,
                              const HeapSnapshotDominatorChange& right) noexcept {
  const std::uint64_t left_magnitude = DeltaMagnitude(retained_size_delta);
  const std::uint64_t right_magnitude = DeltaMagnitude(right.retained_size_delta);
  return left_magnitude != right_magnitude ? left_magnitude > right_magnitude
                                           : node_id < right.node_id;
}

void KeepTopDominatorChange(const std::uint64_t node_id,
                            const std::string_view node_type,
                            const std::string_view node_name,
                            const std::uint64_t baseline_retained_size,
                            const std::uint64_t current_retained_size,
                            const std::int64_t retained_size_delta,
                            const std::size_t result_limit,
                            std::size_t& change_count,
                            bool& heap_ready,
                            std::vector<HeapSnapshotDominatorChange>& changes) {
  ++change_count;
  if (heap_ready && !BetterDominatorCandidate(node_id, retained_size_delta, changes.front())) {
    return;
  }
  HeapSnapshotDominatorChange change;
  change.node_id = node_id;
  change.node_type = BoundedText(node_type, 64);
  change.node_name = BoundedText(node_name);
  change.baseline_retained_size = baseline_retained_size;
  change.current_retained_size = current_retained_size;
  change.retained_size_delta = retained_size_delta;
  if (changes.size() < result_limit) {
    changes.push_back(std::move(change));
    if (changes.size() == result_limit) {
      std::make_heap(changes.begin(), changes.end(), BetterDominatorChange);
      heap_ready = true;
    }
    return;
  }
  std::pop_heap(changes.begin(), changes.end(), BetterDominatorChange);
  changes.back() = std::move(change);
  std::push_heap(changes.begin(), changes.end(), BetterDominatorChange);
}

bool BetterDiffGroup(const HeapSnapshotDiffGroup& left,
                     const HeapSnapshotDiffGroup& right) noexcept {
  const std::uint64_t left_size = DeltaMagnitude(left.self_size_delta);
  const std::uint64_t right_size = DeltaMagnitude(right.self_size_delta);
  if (left_size != right_size) {
    return left_size > right_size;
  }
  const std::uint64_t left_count = DeltaMagnitude(left.count_delta);
  const std::uint64_t right_count = DeltaMagnitude(right.count_delta);
  if (left_count != right_count) {
    return left_count > right_count;
  }
  if (left.node_type != right.node_type) {
    return left.node_type < right.node_type;
  }
  return left.node_name < right.node_name;
}

bool BetterDiffGroupCandidate(const std::int64_t self_size_delta,
                              const std::int64_t count_delta,
                              const DiffSignature& signature,
                              const HeapSnapshotDiffGroup& right) noexcept {
  const std::uint64_t left_size = DeltaMagnitude(self_size_delta);
  const std::uint64_t right_size = DeltaMagnitude(right.self_size_delta);
  if (left_size != right_size) {
    return left_size > right_size;
  }
  const std::uint64_t left_count = DeltaMagnitude(count_delta);
  const std::uint64_t right_count = DeltaMagnitude(right.count_delta);
  if (left_count != right_count) {
    return left_count > right_count;
  }
  if (signature.node_type != right.node_type) {
    return signature.node_type < right.node_type;
  }
  return signature.node_name < right.node_name;
}

void KeepTopDiffGroup(const DiffAccumulator& accumulator,
                      const std::int64_t count_delta,
                      const std::int64_t self_size_delta,
                      const DiffSignature& signature,
                      const std::size_t result_limit,
                      std::size_t& change_count,
                      bool& heap_ready,
                      std::vector<HeapSnapshotDiffGroup>& groups) {
  ++change_count;
  if (heap_ready &&
      !BetterDiffGroupCandidate(self_size_delta, count_delta, signature, groups.front())) {
    return;
  }
  HeapSnapshotDiffGroup group;
  group.node_type = signature.node_type;
  group.node_name = signature.node_name;
  group.baseline_count = accumulator.baseline_count;
  group.current_count = accumulator.current_count;
  group.count_delta = count_delta;
  group.baseline_self_size = accumulator.baseline_self_size;
  group.current_self_size = accumulator.current_self_size;
  group.self_size_delta = self_size_delta;
  if (groups.size() < result_limit) {
    groups.push_back(std::move(group));
    if (groups.size() == result_limit) {
      std::make_heap(groups.begin(), groups.end(), BetterDiffGroup);
      heap_ready = true;
    }
    return;
  }
  std::pop_heap(groups.begin(), groups.end(), BetterDiffGroup);
  groups.back() = std::move(group);
  std::push_heap(groups.begin(), groups.end(), BetterDiffGroup);
}

}  // namespace

bool CompareV8HeapSnapshots(const std::filesystem::path& baseline_path,
                            const std::filesystem::path& current_path,
                            const std::size_t requested_result_limit,
                            HeapSnapshotDiffResult& result,
                            std::string& error) {
  const auto started = std::chrono::steady_clock::now();
  result = {};
  result.result_limit = std::min(requested_result_limit, kHeapSnapshotMaxResults);
  error.clear();
  if (result.result_limit == 0) {
    error = "Heap snapshot diff result limit is invalid";
    return false;
  }

  SnapshotSummary baseline;
  if (!BuildSnapshotSummary(baseline_path, baseline, error)) {
    return false;
  }
  SnapshotSummary current;
  if (!BuildSnapshotSummary(current_path, current, error)) {
    return false;
  }

  result.baseline_file_bytes = baseline.stats.file_bytes;
  result.current_file_bytes = current.stats.file_bytes;
  result.baseline_nodes = baseline.stats.total_nodes;
  result.current_nodes = current.stats.total_nodes;
  result.baseline_edges = baseline.stats.total_edges;
  result.current_edges = current.stats.total_edges;
  result.baseline_reachable_nodes = baseline.reachable_nodes;
  result.current_reachable_nodes = current.reachable_nodes;
  result.baseline_self_size = baseline.total_self_size;
  result.current_self_size = current.total_self_size;
  result.baseline_node_limit_reached = baseline.stats.node_limit_reached;
  result.baseline_edge_limit_reached = baseline.stats.edge_limit_reached;
  result.baseline_string_limit_reached = baseline.stats.string_limit_reached;
  result.current_node_limit_reached = current.stats.node_limit_reached;
  result.current_edge_limit_reached = current.stats.edge_limit_reached;
  result.current_string_limit_reached = current.stats.string_limit_reached;
  result.retained_size_saturated = baseline.size_saturated || current.size_saturated;
  result.self_size_delta = SaturatingDelta(result.current_self_size, result.baseline_self_size,
                                           result.retained_size_saturated);

  const std::size_t signature_reserve =
      std::min(kHeapSnapshotMaxDiffSignatures, baseline.nodes.size() + current.nodes.size());
  std::unordered_map<DiffSignature, std::size_t, DiffSignatureHash, DiffSignatureEqual>
      signature_index;
  signature_index.reserve(signature_reserve);
  std::vector<const DiffSignature*> signature_keys;
  std::vector<DiffAccumulator> accumulators;
  signature_keys.reserve(signature_reserve);
  accumulators.reserve(signature_reserve);
  AccumulateSignatures(baseline, true, signature_index, signature_keys, accumulators,
                       result.aggregation_limit_reached, result.retained_size_saturated);
  AccumulateSignatures(current, false, signature_index, signature_keys, accumulators,
                       result.aggregation_limit_reached, result.retained_size_saturated);

  std::vector<HeapSnapshotDiffGroup> groups;
  groups.reserve(result.result_limit);
  std::size_t group_change_count = 0;
  bool group_heap_ready = false;
  for (std::size_t index = 0; index < accumulators.size(); ++index) {
    const DiffAccumulator& accumulator = accumulators[index];
    bool delta_saturated = false;
    const std::int64_t count_delta =
        SaturatingDelta(accumulator.current_count, accumulator.baseline_count, delta_saturated);
    const std::int64_t self_size_delta = SaturatingDelta(
        accumulator.current_self_size, accumulator.baseline_self_size, delta_saturated);
    result.retained_size_saturated = result.retained_size_saturated || delta_saturated;
    if (count_delta == 0 && self_size_delta == 0) {
      continue;
    }
    const DiffSignature& signature = *signature_keys[index];
    KeepTopDiffGroup(accumulator, count_delta, self_size_delta, signature, result.result_limit,
                     group_change_count, group_heap_ready, groups);
  }
  std::sort(groups.begin(), groups.end(), BetterDiffGroup);
  result.group_result_limit_reached = group_change_count > result.result_limit;
  result.groups = std::move(groups);

  std::size_t baseline_index = 0;
  std::size_t current_index = 0;
  std::size_t dominator_change_count = 0;
  bool dominator_heap_ready = false;
  std::vector<HeapSnapshotDominatorChange> dominators;
  dominators.reserve(result.result_limit);
  while (baseline_index < baseline.nodes.size() || current_index < current.nodes.size()) {
    const SnapshotNodeSummary* baseline_node = nullptr;
    const SnapshotNodeSummary* current_node = nullptr;
    if (current_index >= current.nodes.size() ||
        (baseline_index < baseline.nodes.size() &&
         baseline.nodes[baseline_index].node_id < current.nodes[current_index].node_id)) {
      baseline_node = &baseline.nodes[baseline_index++];
    } else if (baseline_index >= baseline.nodes.size() ||
               current.nodes[current_index].node_id < baseline.nodes[baseline_index].node_id) {
      current_node = &current.nodes[current_index++];
    } else {
      baseline_node = &baseline.nodes[baseline_index++];
      current_node = &current.nodes[current_index++];
    }
    if ((baseline_node != nullptr && IsRoot(*baseline_node)) ||
        (current_node != nullptr && IsRoot(*current_node))) {
      continue;
    }
    const std::uint64_t baseline_retained =
        baseline_node != nullptr && IsReachable(*baseline_node) ? baseline_node->retained_size : 0;
    const std::uint64_t current_retained =
        current_node != nullptr && IsReachable(*current_node) ? current_node->retained_size : 0;
    bool delta_saturated = false;
    const std::int64_t retained_delta =
        SaturatingDelta(current_retained, baseline_retained, delta_saturated);
    result.retained_size_saturated = result.retained_size_saturated || delta_saturated;
    if (retained_delta == 0) {
      continue;
    }
    const bool use_current = current_node != nullptr;
    const SnapshotSummary& name_summary = use_current ? current : baseline;
    const SnapshotNodeSummary& name_node = use_current ? *current_node : *baseline_node;
    KeepTopDominatorChange(name_node.node_id, SummaryType(name_summary, name_node),
                           SummaryName(name_summary, name_node), baseline_retained,
                           current_retained, retained_delta, result.result_limit,
                           dominator_change_count, dominator_heap_ready, dominators);
  }
  std::sort(dominators.begin(), dominators.end(), BetterDominatorChange);
  result.dominator_result_limit_reached = dominator_change_count > result.result_limit;
  result.dominators = std::move(dominators);
  result.duration_ms =
      static_cast<std::uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                                     std::chrono::steady_clock::now() - started)
                                     .count());
  return true;
}

}  // namespace reb
