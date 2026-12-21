// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.
#include "brave/components/reverse_engineering_browser/common/native_js_dispatch_sites.h"

#include <string>

#include "testing/gtest/include/gtest/gtest.h"
namespace reb {
namespace {
// Authored keys; not derived from a captured artifact.
constexpr std::string_view kSites =
    R"({"sites":[{"anchor_offset":120,"artifact_id":"12","artifact_sha256":"00000000000000000000000000000000000000000000000000000000000000ab","byte_offset":118,"shape":"switch","source_length":456,"source_sha256":"0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20"},{"anchor_offset":300,"artifact_id":"12","artifact_sha256":"00000000000000000000000000000000000000000000000000000000000000ab","byte_offset":310,"shape":"indexed-call","source_length":456,"source_sha256":"0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20"}],"version":1})";
std::string Replace(std::string_view text, std::string_view from, std::string_view to) {
  std::string result(text);
  const auto at = result.find(from);
  EXPECT_NE(at, std::string::npos);
  result.replace(at, from.size(), to);
  return result;
}
std::string ManySites(std::size_t count, std::string_view shape) {
  std::string json = R"({"sites":[)";
  for (std::size_t n = 0; n < count; ++n) {
    json +=
        std::string(n ? "," : "") + R"({"anchor_offset":)" + std::to_string(10 + n) +
        R"(,"artifact_id":"18446744073709551615","artifact_sha256":"00000000000000000000000000000000000000000000000000000000000000ab","byte_offset":2147483647,"shape":")" +
        std::string(shape) +
        R"(","source_length":2147483647,"source_sha256":"0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20"})";
  }
  return json + R"(],"version":1})";
}
TEST(NativeJsDispatchSites, ExactRecords) {
  const auto records = ParseNativeJsDispatchSites(kSites);
  ASSERT_EQ(records.size(), 2U * kNativeJsDispatchSiteRecordSize);
  std::array<NativeJsDispatchSite, kNativeJsDispatchSiteLimit> sites{};
  ASSERT_EQ(DecodeNativeJsDispatchSites(records, sites), 2U);
  EXPECT_EQ(sites[0].shape, NativeJsDispatchShape::kSwitch);
  EXPECT_EQ(sites[0].anchor_offset, 120U);
  EXPECT_EQ(sites[0].source_length, 456U);
  EXPECT_EQ(sites[0].source_sha256[0], 1);
  EXPECT_EQ(sites[0].source_sha256[31], 0x20);
  EXPECT_EQ(sites[1].shape, NativeJsDispatchShape::kIndexedCall);
  EXPECT_EQ(sites[1].anchor_offset, 300U);
}
TEST(NativeJsDispatchSites, EveryShape) {
  const std::string_view names[] = {"switch", "indexed-call", "indexed-read", "compare-chain"};
  for (std::uint8_t n = 0; n < 4; ++n) {
    const auto records = ParseNativeJsDispatchSites(ManySites(1, names[n]));
    ASSERT_EQ(records.size(), kNativeJsDispatchSiteRecordSize) << names[n];
    EXPECT_EQ(records[40], n + 1) << names[n];
  }
}
TEST(NativeJsDispatchSites, RejectsAmbiguityAndUnsupportedInputs) {
  EXPECT_TRUE(ParseNativeJsDispatchSites(std::string(kSites) + "\n").empty());
  EXPECT_TRUE(ParseNativeJsDispatchSites(Replace(kSites, "\"sites\":", "\"sites\" :")).empty());
  EXPECT_TRUE(
      ParseNativeJsDispatchSites(Replace(kSites, "\"version\":1", "\"version\":2")).empty());
  EXPECT_TRUE(
      ParseNativeJsDispatchSites(Replace(kSites, "\"shape\":\"switch\"", "\"shape\":\"if-ladder\""))
          .empty());
  EXPECT_TRUE(
      ParseNativeJsDispatchSites(Replace(kSites, "\"anchor_offset\":120", "\"anchor_offset\":456"))
          .empty());
  EXPECT_TRUE(ParseNativeJsDispatchSites(Replace(kSites, "\"anchor_offset\":300",
                                                 "\"anchor_offset\":120"))
                  .empty());  // duplicate (source_sha256, anchor_offset)
  EXPECT_TRUE(ParseNativeJsDispatchSites(
                  Replace(kSites, "\"artifact_id\":\"12\"", "\"artifact_id\":\"012\""))
                  .empty());
  EXPECT_TRUE(
      ParseNativeJsDispatchSites(Replace(kSites, "\"artifact_id\":\"12\"", "\"artifact_id\":12"))
          .empty());
  EXPECT_TRUE(ParseNativeJsDispatchSites(Replace(kSites, "0102030405", "0102030X05")).empty());
  EXPECT_TRUE(ParseNativeJsDispatchSites(Replace(kSites, "0102030405", "0102030A05")).empty());
  EXPECT_TRUE(
      ParseNativeJsDispatchSites(Replace(kSites, "\"byte_offset\":118", "\"byte_offset\":-1"))
          .empty());
  EXPECT_TRUE(ParseNativeJsDispatchSites(R"({"sites":[],"version":1})").empty());
  EXPECT_TRUE(
      ParseNativeJsDispatchSites(std::string(kNativeJsDispatchSitesFileLimit + 1, ' ')).empty());
}
// Every one-byte slot is armable, and a full list of the longest canonical
// sites fits the file limit.
TEST(NativeJsDispatchSites, EverySlotUpToTheLimit) {
  const auto full = ManySites(kNativeJsDispatchSiteLimit, "switch");
  ASSERT_LE(full.size(), kNativeJsDispatchSitesFileLimit);
  const auto records = ParseNativeJsDispatchSites(full);
  ASSERT_EQ(records.size(), kNativeJsDispatchSiteLimit * kNativeJsDispatchSiteRecordSize);
  std::array<NativeJsDispatchSite, kNativeJsDispatchSiteLimit> sites{};
  ASSERT_EQ(DecodeNativeJsDispatchSites(records, sites), kNativeJsDispatchSiteLimit);
  EXPECT_EQ(sites.back().anchor_offset, 10U + kNativeJsDispatchSiteLimit - 1);
  EXPECT_TRUE(
      ParseNativeJsDispatchSites(ManySites(kNativeJsDispatchSiteLimit + 1, "switch")).empty());
}
}  // namespace
}  // namespace reb
