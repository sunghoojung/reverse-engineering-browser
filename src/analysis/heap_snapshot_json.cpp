#include "reb/heap_snapshot.hpp"

#include <cstddef>
#include <iomanip>
#include <sstream>
#include <string>
#include <string_view>

namespace reb {
namespace {

std::string JsonEscape(const std::string_view text) {
  std::ostringstream output;
  for (const char raw_character : text) {
    const auto character = static_cast<unsigned char>(raw_character);
    switch (character) {
      case '"':
        output << "\\\"";
        break;
      case '\\':
        output << "\\\\";
        break;
      case '\b':
        output << "\\b";
        break;
      case '\f':
        output << "\\f";
        break;
      case '\n':
        output << "\\n";
        break;
      case '\r':
        output << "\\r";
        break;
      case '\t':
        output << "\\t";
        break;
      default:
        if (character < 0x20U) {
          output << "\\u" << std::hex << std::setw(4) << std::setfill('0')
                 << static_cast<unsigned int>(character) << std::dec;
        } else {
          output << static_cast<char>(character);
        }
    }
  }
  return output.str();
}

std::string_view SearchScopeName(const HeapSnapshotSearchScope scope) noexcept {
  switch (scope) {
    case HeapSnapshotSearchScope::kReachable:
      return "reachable";
    case HeapSnapshotSearchScope::kUnreachable:
      return "unreachable";
    case HeapSnapshotSearchScope::kAll:
      return "all";
  }
  return "all";
}

}  // namespace

std::string HeapSnapshotSearchResultToJson(const HeapSnapshotSearchResult& result) {
  std::ostringstream output;
  output << "{\"protocol_version\":" << result.protocol_version
         << ",\"file_bytes\":" << result.file_bytes << ",\"total_nodes\":" << result.total_nodes
         << ",\"analyzed_nodes\":" << result.analyzed_nodes
         << ",\"matched_nodes\":" << result.matched_nodes
         << ",\"reachable_nodes\":" << result.reachable_nodes
         << ",\"total_edges\":" << result.total_edges
         << ",\"indexed_edges\":" << result.indexed_edges
         << ",\"total_strings\":" << result.total_strings
         << ",\"duration_ms\":" << result.duration_ms << ",\"scope\":\""
         << SearchScopeName(result.scope) << "\",\"result_limit\":" << result.result_limit
         << ",\"reference_limit\":" << result.reference_limit
         << ",\"result_limit_reached\":" << (result.result_limit_reached ? "true" : "false")
         << ",\"node_limit_reached\":" << (result.node_limit_reached ? "true" : "false")
         << ",\"edge_limit_reached\":" << (result.edge_limit_reached ? "true" : "false")
         << ",\"string_limit_reached\":" << (result.string_limit_reached ? "true" : "false")
         << ",\"retaining_paths_partial\":" << (result.retaining_paths_partial ? "true" : "false")
         << ",\"results\":[";
  for (std::size_t index = 0; index < result.matches.size(); ++index) {
    if (index != 0) {
      output << ',';
    }
    const auto& match = result.matches[index];
    output << "{\"id\":\"" << match.node_id << "\",\"type\":\"" << JsonEscape(match.node_type)
           << "\",\"name\":\"" << JsonEscape(match.node_name)
           << "\",\"self_size\":" << match.self_size
           << ",\"reachable\":" << (match.reachable ? "true" : "false")
           << ",\"incoming_reference_count\":" << match.incoming_reference_count
           << ",\"incoming_reference_limit_reached\":"
           << (match.incoming_reference_limit_reached ? "true" : "false")
           << ",\"retaining_path_complete\":" << (match.retaining_path_complete ? "true" : "false")
           << ",\"retaining_path\":[";
    for (std::size_t path_index = 0; path_index < match.retaining_path.size(); ++path_index) {
      if (path_index != 0) {
        output << ',';
      }
      const auto& step = match.retaining_path[path_index];
      output << "{\"edge_type\":\"" << JsonEscape(step.edge_type) << "\",\"edge\":\""
             << JsonEscape(step.edge_name) << "\",\"type\":\"" << JsonEscape(step.node_type)
             << "\",\"name\":\"" << JsonEscape(step.node_name) << "\"}";
    }
    output << "],\"incoming_references\":[";
    for (std::size_t reference_index = 0; reference_index < match.incoming_references.size();
         ++reference_index) {
      if (reference_index != 0) {
        output << ',';
      }
      const auto& reference = match.incoming_references[reference_index];
      output << "{\"source_id\":\"" << reference.source_node_id << "\",\"edge_type\":\""
             << JsonEscape(reference.edge_type) << "\",\"edge\":\""
             << JsonEscape(reference.edge_name) << "\",\"source_type\":\""
             << JsonEscape(reference.source_node_type) << "\",\"source_name\":\""
             << JsonEscape(reference.source_node_name) << "\"}";
    }
    output << "]}";
  }
  output << "]}";
  return output.str();
}

std::string HeapSnapshotProbeResultToJson(const HeapSnapshotProbeResult& result) {
  std::ostringstream output;
  output << "{\"protocol_version\":" << result.protocol_version
         << ",\"file_bytes\":" << result.file_bytes << ",\"total_nodes\":" << result.total_nodes
         << ",\"analyzed_nodes\":" << result.analyzed_nodes
         << ",\"reachable_nodes\":" << result.reachable_nodes
         << ",\"total_edges\":" << result.total_edges
         << ",\"indexed_edges\":" << result.indexed_edges
         << ",\"total_strings\":" << result.total_strings
         << ",\"duration_ms\":" << result.duration_ms << ",\"scope\":\""
         << SearchScopeName(result.scope)
         << "\",\"match_found\":" << (result.match_found ? "true" : "false")
         << ",\"reachability_indexed\":" << (result.reachability_indexed ? "true" : "false")
         << ",\"node_limit_reached\":" << (result.node_limit_reached ? "true" : "false")
         << ",\"edge_limit_reached\":" << (result.edge_limit_reached ? "true" : "false")
         << ",\"string_limit_reached\":" << (result.string_limit_reached ? "true" : "false")
         << ",\"match\":";
  if (result.match_found) {
    output << "{\"id\":\"" << result.match.node_id << "\",\"type\":\""
           << JsonEscape(result.match.node_type) << "\",\"name\":\""
           << JsonEscape(result.match.node_name) << "\",\"self_size\":" << result.match.self_size
           << '}';
  } else {
    output << "null";
  }
  output << '}';
  return output.str();
}

std::string HeapSnapshotDiffResultToJson(const HeapSnapshotDiffResult& result) {
  std::ostringstream output;
  output << "{\"protocol_version\":" << result.protocol_version
         << ",\"baseline_file_bytes\":" << result.baseline_file_bytes
         << ",\"current_file_bytes\":" << result.current_file_bytes
         << ",\"baseline_nodes\":" << result.baseline_nodes
         << ",\"current_nodes\":" << result.current_nodes
         << ",\"baseline_edges\":" << result.baseline_edges
         << ",\"current_edges\":" << result.current_edges
         << ",\"baseline_reachable_nodes\":" << result.baseline_reachable_nodes
         << ",\"current_reachable_nodes\":" << result.current_reachable_nodes
         << ",\"baseline_self_size\":" << result.baseline_self_size
         << ",\"current_self_size\":" << result.current_self_size
         << ",\"self_size_delta\":" << result.self_size_delta
         << ",\"duration_ms\":" << result.duration_ms << ",\"result_limit\":" << result.result_limit
         << ",\"group_result_limit_reached\":"
         << (result.group_result_limit_reached ? "true" : "false")
         << ",\"dominator_result_limit_reached\":"
         << (result.dominator_result_limit_reached ? "true" : "false")
         << ",\"aggregation_limit_reached\":"
         << (result.aggregation_limit_reached ? "true" : "false")
         << ",\"baseline_node_limit_reached\":"
         << (result.baseline_node_limit_reached ? "true" : "false")
         << ",\"baseline_edge_limit_reached\":"
         << (result.baseline_edge_limit_reached ? "true" : "false")
         << ",\"baseline_string_limit_reached\":"
         << (result.baseline_string_limit_reached ? "true" : "false")
         << ",\"current_node_limit_reached\":"
         << (result.current_node_limit_reached ? "true" : "false")
         << ",\"current_edge_limit_reached\":"
         << (result.current_edge_limit_reached ? "true" : "false")
         << ",\"current_string_limit_reached\":"
         << (result.current_string_limit_reached ? "true" : "false")
         << ",\"retained_size_saturated\":" << (result.retained_size_saturated ? "true" : "false")
         << ",\"groups\":[";
  for (std::size_t index = 0; index < result.groups.size(); ++index) {
    if (index != 0) {
      output << ',';
    }
    const auto& group = result.groups[index];
    output << "{\"type\":\"" << JsonEscape(group.node_type) << "\",\"name\":\""
           << JsonEscape(group.node_name) << "\",\"baseline_count\":" << group.baseline_count
           << ",\"current_count\":" << group.current_count
           << ",\"count_delta\":" << group.count_delta
           << ",\"baseline_self_size\":" << group.baseline_self_size
           << ",\"current_self_size\":" << group.current_self_size
           << ",\"self_size_delta\":" << group.self_size_delta << '}';
  }
  output << "],\"dominators\":[";
  for (std::size_t index = 0; index < result.dominators.size(); ++index) {
    if (index != 0) {
      output << ',';
    }
    const auto& change = result.dominators[index];
    output << "{\"id\":\"" << change.node_id << "\",\"type\":\"" << JsonEscape(change.node_type)
           << "\",\"name\":\"" << JsonEscape(change.node_name)
           << "\",\"baseline_retained_size\":" << change.baseline_retained_size
           << ",\"current_retained_size\":" << change.current_retained_size
           << ",\"retained_size_delta\":" << change.retained_size_delta << '}';
  }
  output << "]}";
  return output.str();
}

}  // namespace reb
