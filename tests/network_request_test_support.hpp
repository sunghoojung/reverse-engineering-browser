// Failure count, golden records and the event fixture shared by the network
// request wire test sources.
#ifndef REB_TESTS_NETWORK_REQUEST_TEST_SUPPORT_HPP_
#define REB_TESTS_NETWORK_REQUEST_TEST_SUPPORT_HPP_

#include <array>
#include <cstddef>
#include <string>
#include <utility>
#include <vector>

#include "reb/event.hpp"

namespace network_request_test {

extern int failures;
extern std::vector<std::pair<std::string, reb::EventRecord>> golden;

void Check(bool condition, const std::string& message);
reb::EventRecord Event(reb::EventType type, const std::array<std::byte, 128>& payload);

void CheckBodyStates();
void CheckTargets();
void CheckResponseBodies();
void CheckHeaderBlocks();
void CheckCookies();

}  // namespace network_request_test

#endif  // REB_TESTS_NETWORK_REQUEST_TEST_SUPPORT_HPP_
